mod autostart;
mod client;
mod clipboard;
mod config;
mod discovery;
mod history;
mod i18n;
mod server;
mod shortcuts;
mod tray;
mod updater;

use crate::client::TransferContext;
use crate::config::Config;
use crate::discovery::{DiscoveryHandle, PeerMap};
use crate::history::TransferHistory;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use tokio::sync::{broadcast, watch};
use tracing::{error, info};
use tracing_subscriber::EnvFilter;

fn init_logging() {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("landrop=info,warn"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .init();
}

fn main() {
    // Obsługa subkomend CLI (np. `landrop send-files`, `landrop send-folder`, `landrop send-clipboard`)
    match shortcuts::try_handle_cli_args() {
        Ok(true) => return,
        Ok(false) => {}
        Err(e) => {
            eprintln!("Błąd: {e}");
            std::process::exit(1);
        }
    }

    init_logging();
    info!("Uruchamianie LanDrop v{}", env!("CARGO_PKG_VERSION"));

    let initial_config = match Config::load_or_create() {
        Ok(cfg) => cfg,
        Err(e) => {
            error!("Błąd ładowania konfiguracji: {e}");
            std::process::exit(1);
        }
    };

    if let Err(e) = initial_config.ensure_download_dir() {
        error!(
            "Nie udało się utworzyć katalogu pobranych {}: {e}",
            initial_config.resolved_download_dir().display()
        );
    }

    // Usuń pozostałości po przerwanym stagingu z poprzedniej sesji
    let _ = std::fs::remove_dir_all(Config::staging_dir());

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("Nie udało się utworzyć runtime Tokio");

    let shared_config = Arc::new(RwLock::new(initial_config.clone()));
    let peers: PeerMap = Arc::new(RwLock::new(HashMap::new()));
    let history = TransferHistory::load();
    let (ui_tx, _) = broadcast::channel::<()>(64);
    let (port_tx, port_rx) = watch::channel(initial_config.device.port);
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let restart_flag = Arc::new(AtomicBool::new(false));

    // Uruchomienie mDNS discovery wewnątrz kontekstu Tokio
    let discovery = {
        let _guard = runtime.enter();
        match DiscoveryHandle::start(&initial_config, peers.clone(), ui_tx.clone()) {
            Ok(handle) => Arc::new(handle),
            Err(e) => {
                error!("Błąd uruchamiania mDNS discovery: {e}");
                std::process::exit(1);
            }
        }
    };

    // Uruchomienie serwera HTTP (axum) w tle z dynamicznym restartem po zmianie portu
    let server_config = shared_config.clone();
    let server_history = history.clone();
    let server_ui_tx = ui_tx.clone();
    let server_shutdown_rx = shutdown_rx.clone();
    let server_handle = runtime.spawn(async move {
        if let Err(e) = server::run_server(
            server_config,
            server_history,
            server_ui_tx,
            port_rx,
            server_shutdown_rx,
        )
        .await
        {
            error!("Serwer HTTP zakończył działanie z błędem: {e}");
        }
    });

    // Automatyczne sprawdzanie i instalowanie aktualizacji z GitHub Releases w tle
    updater::spawn_background_updater(
        runtime.handle(),
        shared_config.clone(),
        restart_flag.clone(),
        shutdown_tx.clone(),
    );

    // Obsługa sygnałów systemowych (Ctrl+C / SIGTERM), aby czysto wyrejestrować mDNS
    let sig_shutdown_tx = shutdown_tx.clone();
    runtime.spawn(async move {
        wait_for_shutdown_signal().await;
        info!("Otrzymano sygnał zamknięcia – kończenie pracy LanDrop...");
        let _ = sig_shutdown_tx.send(true);
    });

    let transfer_ctx = TransferContext {
        config: shared_config,
        history,
        ui_tx,
    };

    // Główna pętla zasobnika systemowego / paska menu na głównym wątku
    let tray_result = tray::run_tray(
        runtime.handle().clone(),
        transfer_ctx,
        peers,
        discovery.clone(),
        port_tx,
        restart_flag.clone(),
        shutdown_tx.clone(),
    );

    let _ = shutdown_tx.send(true);
    discovery.shutdown();
    runtime.block_on(async {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), server_handle).await;
    });

    if restart_flag.load(Ordering::SeqCst) {
        drop(runtime);
        updater::relaunch_self();
    }

    if let Err(e) = tray_result {
        error!("Błąd zasobnika systemowego: {e}");
        std::process::exit(1);
    }

    info!("LanDrop zakończył działanie.");
}

async fn wait_for_shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut sigterm = signal(SignalKind::terminate()).ok();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = async {
                if let Some(ref mut s) = sigterm {
                    s.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
        }
    }

    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
