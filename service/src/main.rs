/* SPDX-FileCopyrightText: 2026 Tim Hegemann <hegemann@informatik.uni-wuerzburg.de>
 * SPDX-License-Identifier: AGPL-3.0-or-later
 */

use anyhow::Result;
use tiny_dblp_service::{App, config::Config};

#[tokio::main(worker_threads = 2)]
async fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.as_slice() {
        [] => {}
        [arg] if arg == "--help" || arg == "-h" => {
            println!(
                "tiny-dblp-service: read-only Publines JSON API\n\nConfiguration via environment:\n  TINY_DBLP_DB                Required schema-2 SQLite path\n  TINY_DBLP_BIND              127.0.0.1:8080\n  TINY_DBLP_CONCURRENCY       2 (1..=8)\n  TINY_DBLP_MIN_QUERY_LENGTH  3 (1..=64)\n  TINY_DBLP_SEARCH_LIMIT      25 (1..=100)\n\nTLS, CORS, and compression belong to the reverse proxy."
            );
            return Ok(());
        }
        [arg] if arg == "--version" || arg == "-V" => {
            println!("tiny-dblp-service {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        _ => anyhow::bail!("unknown arguments; use --help (configuration is via environment)"),
    }
    let config = Config::from_env()?;
    let app = App::new(config.clone())?;
    let listener = tokio::net::TcpListener::bind(config.bind).await?;
    eprintln!(
        "tiny-dblp-service {} listening on {}; {} read-only workers",
        env!("CARGO_PKG_VERSION"),
        listener.local_addr()?,
        config.concurrency
    );
    let shutdown_app = app.clone();
    axum::serve(listener, app.router())
        .with_graceful_shutdown(async move {
            #[cfg(unix)]
            {
                let mut terminate =
                    tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                        .expect("install SIGTERM handler");
                tokio::select! {
                    result = tokio::signal::ctrl_c() => match result {
                        Ok(()) => eprintln!("graceful shutdown requested: SIGINT"),
                        Err(error) => eprintln!("shutdown requested: SIGINT listener failed: {error}"),
                    },
                    _ = terminate.recv() => eprintln!("graceful shutdown requested: SIGTERM"),
                }
            }
            #[cfg(not(unix))]
            {
                match tokio::signal::ctrl_c().await {
                    Ok(()) => eprintln!("graceful shutdown requested: SIGINT"),
                    Err(error) => eprintln!("shutdown requested: SIGINT listener failed: {error}"),
                }
            }
            shutdown_app.stop();
        })
        .await?;
    eprintln!("graceful shutdown complete");
    Ok(())
}
