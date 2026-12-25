//! The web interface of Novelo.

mod app;
mod assets;
mod config;
mod guard;
mod map;
mod markdown;
#[cfg(test)]
mod tests;
mod views;

use std::{error::Error, process::ExitCode};

use clap::Parser;
use novelo_core::Library;
use tokio::net::TcpListener;

use config::{Cli, Config};

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("novelo: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), Box<dyn Error>> {
    let config = Config::load(Cli::parse())?;
    let library = Library::open(&config.notes_dir)?;
    let listener = TcpListener::bind(config.listen)
        .await
        .map_err(|error| format!("can't listen on {}: {error}", config.listen))?;
    println!("Notes: {}", config.notes_dir.display());
    println!("Open http://{}", listener.local_addr()?);
    axum::serve(listener, app::router(library))
        .with_graceful_shutdown(async {
            // Without the signal, only a forced stop is left, which is safe.
            if tokio::signal::ctrl_c().await.is_err() {
                std::future::pending::<()>().await;
            }
        })
        .await?;
    Ok(())
}
