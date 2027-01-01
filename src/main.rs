//! ============================================================================
//! Module:      crate::main
//! Purpose:     Application entry point, CLI dispatch, and HTTP server startup.
//! Details:     Initialises SQLite storage, private
//!              secrets vault, authentication, background retention timer, and
//!              loopback HTTP listeners with graceful OS signal shutdown.
//! ============================================================================

#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::todo,
        clippy::unimplemented,
        clippy::dbg_macro,
        clippy::await_holding_lock,
    )
)]

mod auth;
mod books;
mod calculator;
mod calculators;
mod clubs;
mod daily_offers;
mod deposits;
mod ev;
mod external_api;
mod football;
mod gmail;
mod ledger;
mod maintenance;
mod odds;
mod overall;
mod profiles;
mod secret_cli;
mod secrets;
mod server;
mod settings;
mod store;
mod tasks;
mod transfer;
mod web;

use std::{path::PathBuf, sync::Arc};

type StartupResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// Application entry point.
///
/// Handles `secret` CLI subcommands directly; otherwise validates runtime
/// configuration, opens storage and secrets, starts the retention task, and
/// serves the web API until SIGTERM or Ctrl-C.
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
    ledger::repair_open_estimates(&store)?;
    ledger::review::auto_settle_if_enabled(&store)?;
    let secrets = secrets::Secrets::open(&data_dir)?;
    let local_settings = std::env::var_os("APP_LOCAL_SETTINGS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| data_dir.join("local-settings"));
    let secure = secure_cookie(
        std::env::var("APP_SECURE_COOKIE").ok().as_deref(),
        std::env::var_os("RAILWAY_ENVIRONMENT").is_some(),
    );
    let local_address = std::env::var_os("APP_LOCAL_BIND");
    let auth = auth::Auth::new(&secrets, &local_settings, secure, local_address.is_some())?;
    let app = Arc::new(server::App {
        store,
        secrets,
        auth,
        external_api: external_api::ExternalApi::default(),
        gmail: gmail::Gmail::new(),
        refresh: odds::refresh::Refresh::new()?,
        maintenance: maintenance::Maintenance::from_env()?,
    });
    let _timer = maintenance::spawn_retention_task(app.clone());
    let _clubs_timer = clubs::spawn_weekly_task(app.clone());
    let address = bind_address(
        std::env::var("PORT").ok().as_deref(),
        std::env::var("APP_BIND").ok().as_deref(),
    )?;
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

/// Resolves whether session cookies require HTTPS (`Secure`), defaulting to `true` on Railway.
fn secure_cookie(env_secure: Option<&str>, on_railway: bool) -> bool {
    match env_secure {
        Some(value) => value == "true",
        None => on_railway,
    }
}

/// Resolves the primary HTTP listener bind address, preferring PaaS `PORT` when present.
fn bind_address(port: Option<&str>, app_bind: Option<&str>) -> StartupResult<String> {
    if let Some(raw) = port.map(str::trim).filter(|value| !value.is_empty()) {
        let port: u16 = raw
            .parse()
            .map_err(|_| "PORT must be a valid TCP port number (1-65535).")?;
        if port == 0 {
            return Err("PORT must be a valid TCP port number (1-65535).".into());
        }
        return Ok(format!("0.0.0.0:{port}"));
    }
    Ok(app_bind
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("127.0.0.1:8080")
        .to_owned())
}

/// Waits for a graceful shutdown signal (SIGTERM or Ctrl-C on Unix, Ctrl-C elsewhere).
async fn shutdown() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut terminate) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = terminate.recv() => {}
                _ = tokio::signal::ctrl_c() => {}
            }
        } else {
            let _ = tokio::signal::ctrl_c().await;
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

#[cfg(test)]
mod tests {
    use super::{bind_address, secure_cookie};

    #[test]
    fn resolves_bind_address_with_paas_port_precedence() {
        assert_eq!(bind_address(Some("3000"), Some("0.0.0.0:8080")).unwrap(), "0.0.0.0:3000");
        assert_eq!(bind_address(None, Some("0.0.0.0:8080")).unwrap(), "0.0.0.0:8080");
        assert_eq!(bind_address(None, None).unwrap(), "127.0.0.1:8080");
        assert!(bind_address(Some("0"), None).is_err());
        assert!(bind_address(Some("not-a-port"), None).is_err());
    }

    #[test]
    fn defaults_secure_cookie_on_railway_unless_overridden() {
        assert!(!secure_cookie(None, false));
        assert!(secure_cookie(None, true));
        assert!(secure_cookie(Some("true"), false));
        assert!(!secure_cookie(Some("false"), true));
    }
}
