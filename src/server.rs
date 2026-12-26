use crate::client::{format_bytes, send_notification};
use crate::config::Config;
use crate::history::{
    HistoryEntry, TransferDirection, TransferHistory, TransferKind, save_clipboard_image_cache,
    truncate_chars,
};
use crate::i18n::Strings;
use axum::Router;
use axum::body::Body;
use axum::extract::{DefaultBodyLimit, FromRequest, Multipart, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Json};
use axum::routing::{get, post};
use futures_util::StreamExt;
use percent_encoding::percent_decode_str;
use serde::Serialize;
use std::net::SocketAddr;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, RwLock};
use tokio::fs::{self, File, OpenOptions};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;
use tokio::sync::{broadcast, watch};
use tokio_util::io::SyncIoBridge;
use tracing::{error, info, warn};

const MAX_CLIPBOARD_BYTES: usize = 32 * 1024 * 1024; // 32 MB

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<RwLock<Config>>,
    pub history: TransferHistory,
    pub ui_tx: broadcast::Sender<()>,
}

#[derive(Serialize)]
struct PingResponse {
    status: &'static str,
    name: String,
    version: &'static str,
}

#[derive(Serialize)]
struct UploadResponse {
    status: &'static str,
    files: Vec<SavedFileInfo>,
}

#[derive(Serialize)]
struct FolderUploadResponse {
    status: &'static str,
    folder: String,
    files_count: u64,
    bytes: u64,
}

#[derive(Serialize)]
struct ClipboardResponse {
    status: &'static str,
    kind: &'static str,
    bytes: usize,
}

#[derive(Serialize)]
struct SavedFileInfo {
    filename: String,
    bytes: u64,
    #[serde(skip)]
    path: PathBuf,
}

#[derive(Serialize)]
struct ErrorResponse {
    error: String,
}

pub fn build_router(
    config: Arc<RwLock<Config>>,
    history: TransferHistory,
    ui_tx: broadcast::Sender<()>,
) -> Router {
    let state = AppState {
        config,
        history,
        ui_tx,
    };
    Router::new()
        .route("/ping", get(ping_handler))
        .route("/upload", post(upload_handler))
        .route("/upload-folder", post(upload_folder_handler))
        .route("/clipboard", post(clipboard_handler))
        // Wyłączamy domyślny limit 2 MB w Axum, aby móc streamować duże pliki i foldery prosto na dysk.
        .layer(DefaultBodyLimit::disable())
        .with_state(state)
}

/// Uruchamia serwer HTTP `axum` z obsługą czystego zamknięcia oraz dynamicznej zmiany portu bez restartu.
pub async fn run_server(
    config: Arc<RwLock<Config>>,
    history: TransferHistory,
    ui_tx: broadcast::Sender<()>,
    mut port_rx: watch::Receiver<u16>,
    mut shutdown_rx: watch::Receiver<bool>,
) -> Result<(), String> {
    loop {
        if *shutdown_rx.borrow() {
            return Ok(());
        }

        let port = *port_rx.borrow();
        let addr = SocketAddr::from(([0, 0, 0, 0], port));
        let listener = match TcpListener::bind(addr).await {
            Ok(l) => l,
            Err(e) => {
                error!("Nie udało się zbindować serwera HTTP na {addr}: {e}");
                // Czekaj na zmianę portu lub zamknięcie aplikacji
                tokio::select! {
                    _ = shutdown_rx.wait_for(|v| *v) => return Ok(()),
                    res = port_rx.changed() => {
                        if res.is_err() {
                            return Err(format!("Nie udało się zbindować serwera HTTP na {addr}: {e}"));
                        }
                        continue;
                    }
                }
            }
        };

        info!("Serwer HTTP LanDrop nasłuchuje na http://{addr}");
        let app = build_router(config.clone(), history.clone(), ui_tx.clone());

        let mut shutdown_clone = shutdown_rx.clone();
        let mut port_clone = port_rx.clone();
        let mut restart_requested = false;

        let serve_res = axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                tokio::select! {
                    _ = shutdown_clone.wait_for(|v| *v) => {
                        info!("Zatrzymywanie serwera HTTP...");
                    }
                    res = port_clone.changed() => {
                        if res.is_ok() {
                            info!("Zmiana portu serwera HTTP na {} – restartowanie nasłuchu...", *port_clone.borrow());
                        }
                    }
                }
            })
            .await;

        if let Err(e) = serve_res {
            error!("Błąd serwera HTTP: {e}");
        }

        if *shutdown_rx.borrow() {
            return Ok(());
        }

        if port_rx.has_changed().unwrap_or(false) {
            let _ = port_rx.borrow_and_update();
            restart_requested = true;
        }
        if !restart_requested {
            return Ok(());
        }
    }
}

fn read_cfg(state: &AppState) -> Config {
    state
        .config
        .read()
        .map(|g| g.clone())
        .unwrap_or_default()
}

fn verify_auth(headers: &HeaderMap, cfg: &Config) -> Result<(), axum::response::Response> {
    if cfg.device.auth_token.is_empty() {
        return Ok(());
    }
    let provided = headers
        .get("x-auth-token")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !constant_time_eq(provided.as_bytes(), cfg.device.auth_token.as_bytes()) {
        warn!("Odrzucono żądanie – nieprawidłowy nagłówek X-Auth-Token");
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(ErrorResponse {
                error: "Unauthorized: invalid or missing X-Auth-Token".to_string(),
            }),
        )
            .into_response());
    }
    Ok(())
}

async fn ping_handler(State(state): State<AppState>) -> Json<PingResponse> {
    let cfg = read_cfg(&state);
    Json(PingResponse {
        status: "ok",
        name: cfg.device.name,
        version: env!("CARGO_PKG_VERSION"),
    })
}

async fn upload_handler(
    State(state): State<AppState>,
    req: Request<Body>,
) -> impl IntoResponse {
    let cfg = read_cfg(&state);
    let headers = req.headers();

    if let Err(resp) = verify_auth(headers, &cfg) {
        return resp;
    }

    let tr = cfg.tr();
    let sender_name = decode_header(headers, "x-sender-name")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| tr.msg_unknown_device.to_string());

    let target_dir = if cfg.device.ask_save_location {
        ensure_private_staging_dir().await
    } else {
        Ok(cfg.resolved_download_dir())
    };
    let target_dir = match target_dir {
        Ok(d) => d,
        Err(e) => {
            error!("Nie udało się utworzyć katalogu staging: {e}");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorResponse {
                    error: format!("Cannot create staging directory: {e}"),
                }),
            )
                .into_response();
        }
    };

    if let Err(e) = fs::create_dir_all(&target_dir).await {
        error!(
            "Nie udało się utworzyć katalogu docelowego {}: {e}",
            target_dir.display()
        );
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorResponse {
                error: format!("Cannot create download directory: {e}"),
            }),
        )
            .into_response();
    }

    let is_multipart = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|ct| ct.to_ascii_lowercase().starts_with("multipart/form-data"))
        .unwrap_or(false);

    let result = if is_multipart {
        handle_multipart_upload(req, &state, &target_dir).await
    } else {
        let raw_name = decode_header(headers, "x-file-name")
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "received_file".to_string());
        handle_raw_stream_upload(req.into_body(), &target_dir, &raw_name).await
    };

    match result {
        Ok(saved_files) => {
            if cfg.device.ask_save_location {
                // Odpowiadamy natychmiast 200 OK (unikając timeoutu klienta), a dialog zapisu otwieramy w tle.
                let default_dir = cfg.resolved_download_dir();
                let history = state.history.clone();
                let ui_tx = state.ui_tx.clone();
                let notifications = cfg.device.notifications;
                let sender = sender_name.clone();
                let items: Vec<(String, u64, PathBuf)> = saved_files
                    .iter()
                    .map(|f| (f.filename.clone(), f.bytes, f.path.clone()))
                    .collect();

                tokio::spawn(async move {
                    finalize_asked_files(
                        items,
                        default_dir,
                        sender,
                        notifications,
                        tr,
                        history,
                        ui_tx,
                    )
                    .await;
                });
            } else {
                let total_files = saved_files.len();
                let total_bytes: u64 = saved_files.iter().map(|f| f.bytes).sum();

                for saved in &saved_files {
                    info!(
                        "Odebrano plik '{}' ({}) od '{}'",
                        saved.filename,
                        format_bytes(saved.bytes),
                        sender_name
                    );
                    state.history.record(HistoryEntry::new(
                        TransferDirection::Received,
                        TransferKind::File,
                        saved.filename.clone(),
                        saved.bytes,
                        sender_name.clone(),
                        Some(saved.path.clone()),
                        None,
                    ));
                }
                let _ = state.ui_tx.send(());

                if cfg.device.notifications && total_files > 0 {
                    let title = tr.notif_received_file_title.to_string();
                    let body = if total_files == 1 {
                        format!(
                            "{} ({}) {} {}",
                            saved_files[0].filename,
                            format_bytes(saved_files[0].bytes),
                            tr.msg_from_word,
                            sender_name
                        )
                    } else {
                        format!(
                            "{total_files} {} ({}) {} {}",
                            tr.msg_files_word,
                            format_bytes(total_bytes),
                            tr.msg_from_word,
                            sender_name
                        )
                    };
                    tokio::task::spawn_blocking(move || send_notification(&title, &body));
                }
            }

            (
                StatusCode::OK,
                Json(UploadResponse {
                    status: "ok",
                    files: saved_files,
                }),
            )
                .into_response()
        }
        Err((status, msg)) => {
            error!("Błąd odbierania pliku: {msg}");
            (status, Json(ErrorResponse { error: msg })).into_response()
        }
    }
}

async fn upload_folder_handler(
    State(state): State<AppState>,
    req: Request<Body>,
) -> impl IntoResponse {
    let cfg = read_cfg(&state);
    let headers = req.headers();

    if let Err(resp) = verify_auth(headers, &cfg) {
        return resp;
    }

    let tr = cfg.tr();
    let sender_name = decode_header(headers, "x-sender-name")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| tr.msg_unknown_device.to_string());

    let raw_folder_name = decode_header(headers, "x-folder-name")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "received_folder".to_string());
    let clean_folder = sanitize_filename(&raw_folder_name);

    let parent_dir = if cfg.device.ask_save_location {
        match ensure_private_staging_dir().await {
            Ok(d) => d,
            Err(e) => {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(ErrorResponse {
                        error: format!("Cannot create staging directory: {e}"),
                    }),
                )
                    .into_response();
            }
        }
    } else {
        cfg.resolved_download_dir()
    };

    if let Err(e) = fs::create_dir_all(&parent_dir).await {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorResponse {
                error: format!("Cannot create target directory: {e}"),
            }),
        )
            .into_response();
    }

    let dest_dir = match create_unique_dir(&parent_dir, &clean_folder).await {
        Ok(d) => d,
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorResponse {
                    error: format!("Cannot create folder: {e}"),
                }),
            )
                .into_response();
        }
    };

    // Strumieniowe rozpakowywanie archiwum TAR przez duplex pipe
    let (mut writer, reader) = tokio::io::duplex(256 * 1024);
    let dest_for_unpack = dest_dir.clone();

    let unpack_task = tokio::task::spawn_blocking(move || {
        let sync_reader = SyncIoBridge::new(reader);
        unpack_tar_safely(sync_reader, &dest_for_unpack)
    });

    let mut stream = req.into_body().into_data_stream();
    let mut stream_err: Option<String> = None;

    while let Some(chunk_res) = stream.next().await {
        match chunk_res {
            Ok(chunk) => {
                if let Err(e) = writer.write_all(&chunk).await {
                    stream_err = Some(format!("Błąd strumienia rozpakowywania: {e}"));
                    break;
                }
            }
            Err(e) => {
                stream_err = Some(format!("Błąd sieci podczas odbioru folderu: {e}"));
                break;
            }
        }
    }
    drop(writer);

    let unpack_res = unpack_task
        .await
        .map_err(|e| format!("Błąd wątku rozpakowywania: {e}"))
        .and_then(|r| r);

    if let Some(err) = stream_err {
        let _ = fs::remove_dir_all(&dest_dir).await;
        error!("Błąd odbierania folderu: {err}");
        return (
            StatusCode::BAD_REQUEST,
            Json(ErrorResponse { error: err }),
        )
            .into_response();
    }

    match unpack_res {
        Ok((files_count, total_bytes)) => {
            let final_folder_name = dest_dir
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or(clean_folder.clone());

            if cfg.device.ask_save_location {
                let default_dir = cfg.resolved_download_dir();
                let history = state.history.clone();
                let ui_tx = state.ui_tx.clone();
                let notifications = cfg.device.notifications;
                let sender = sender_name.clone();
                let staged_path = dest_dir.clone();
                let wanted_name = clean_folder.clone();

                tokio::spawn(async move {
                    finalize_asked_folder(
                        staged_path,
                        wanted_name,
                        files_count,
                        total_bytes,
                        default_dir,
                        sender,
                        notifications,
                        tr,
                        history,
                        ui_tx,
                    )
                    .await;
                });
            } else {
                info!(
                    "Odebrano folder '{}' ({files_count} plików, {}) od '{}'",
                    final_folder_name,
                    format_bytes(total_bytes),
                    sender_name
                );
                state.history.record(HistoryEntry::new(
                    TransferDirection::Received,
                    TransferKind::Folder,
                    final_folder_name.clone(),
                    total_bytes,
                    sender_name.clone(),
                    Some(dest_dir.clone()),
                    None,
                ));
                let _ = state.ui_tx.send(());

                if cfg.device.notifications {
                    let title = tr.notif_received_folder_title.to_string();
                    let body = format!(
                        "{}/ ({files_count} {}, {}) {} {}",
                        final_folder_name,
                        tr.msg_files_word,
                        format_bytes(total_bytes),
                        tr.msg_from_word,
                        sender_name
                    );
                    tokio::task::spawn_blocking(move || send_notification(&title, &body));
                }
            }

            (
                StatusCode::OK,
                Json(FolderUploadResponse {
                    status: "ok",
                    folder: final_folder_name,
                    files_count,
                    bytes: total_bytes,
                }),
            )
                .into_response()
        }
        Err(err) => {
            let _ = fs::remove_dir_all(&dest_dir).await;
            error!("Błąd rozpakowywania folderu: {err}");
            (
                StatusCode::BAD_REQUEST,
                Json(ErrorResponse { error: err }),
            )
                .into_response()
        }
    }
}

async fn clipboard_handler(
    State(state): State<AppState>,
    req: Request<Body>,
) -> impl IntoResponse {
    let cfg = read_cfg(&state);
    let headers = req.headers();

    if let Err(resp) = verify_auth(headers, &cfg) {
        return resp;
    }

    let tr = cfg.tr();
    let sender_name = decode_header(headers, "x-sender-name")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| tr.msg_unknown_device.to_string());

    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("text/plain")
        .to_ascii_lowercase();

    let bytes = match axum::body::to_bytes(req.into_body(), MAX_CLIPBOARD_BYTES).await {
        Ok(b) => b,
        Err(e) => {
            return (
                StatusCode::PAYLOAD_TOO_LARGE,
                Json(ErrorResponse {
                    error: format!("Clipboard payload exceeds limit or read failed: {e}"),
                }),
            )
                .into_response();
        }
    };

    if bytes.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(ErrorResponse {
                error: "Empty clipboard payload".to_string(),
            }),
        )
            .into_response();
    }

    if content_type.starts_with("image/") {
        let png_vec = bytes.to_vec();
        let len = png_vec.len();

        // Zapisz kopię PNG w cache, żeby można było ponownie skopiować z historii
        let cached_path = save_clipboard_image_cache(&png_vec).await;

        let dims = if cfg.device.auto_clipboard {
            let png_for_cb = png_vec.clone();
            match tokio::task::spawn_blocking(move || crate::clipboard::set_image_png(&png_for_cb))
                .await
            {
                Ok(Ok(d)) => Some(d),
                Ok(Err(e)) => {
                    warn!("Nie udało się ustawić obrazu w schowku: {e}");
                    None
                }
                Err(e) => {
                    warn!("Błąd wątku schowka: {e}");
                    None
                }
            }
        } else {
            image::load_from_memory(&png_vec)
                .ok()
                .map(|img| (img.width(), img.height()))
        };

        let label = match dims {
            Some((w, h)) => format!("{w}×{h} px"),
            None => tr.msg_clipboard_image_label.to_string(),
        };

        info!("Odebrano obraz do schowka ({label}, {}) od '{sender_name}'", format_bytes(len as u64));
        state.history.record(HistoryEntry::new(
            TransferDirection::Received,
            TransferKind::ClipboardImage,
            label.clone(),
            len as u64,
            sender_name.clone(),
            cached_path,
            None,
        ));
        let _ = state.ui_tx.send(());

        if cfg.device.notifications {
            let title = if cfg.device.auto_clipboard {
                tr.notif_clipboard_image_copied_title.to_string()
            } else {
                tr.notif_clipboard_image_received_title.to_string()
            };
            let body = format!(
                "{label} ({}) {} {sender_name}",
                format_bytes(len as u64),
                tr.msg_from_word
            );
            tokio::task::spawn_blocking(move || send_notification(&title, &body));
        }

        return (
            StatusCode::OK,
            Json(ClipboardResponse {
                status: "ok",
                kind: "image",
                bytes: len,
            }),
        )
            .into_response();
    }

    // Domyślnie: tekst
    let text = String::from_utf8_lossy(&bytes).to_string();
    let len = bytes.len();

    if cfg.device.auto_clipboard {
        let text_for_cb = text.clone();
        match tokio::task::spawn_blocking(move || crate::clipboard::set_text(&text_for_cb)).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => warn!("Nie udało się zapisać tekstu w schowku: {e}"),
            Err(e) => warn!("Błąd wątku schowka: {e}"),
        }
    }

    let preview = truncate_chars(&text, 64);
    info!("Odebrano schowek tekstowy ({} B) od '{sender_name}'", len);

    state.history.record(HistoryEntry::new(
        TransferDirection::Received,
        TransferKind::ClipboardText,
        preview.clone(),
        len as u64,
        sender_name.clone(),
        None,
        Some(text),
    ));
    let _ = state.ui_tx.send(());

    if cfg.device.notifications {
        let title = if cfg.device.auto_clipboard {
            tr.notif_clipboard_copied_title.to_string()
        } else {
            tr.notif_clipboard_received_title.to_string()
        };
        let body = format!("\"{preview}\" {} {sender_name}", tr.msg_from_word);
        tokio::task::spawn_blocking(move || send_notification(&title, &body));
    }

    (
        StatusCode::OK,
        Json(ClipboardResponse {
            status: "ok",
            kind: "text",
            bytes: len,
        }),
    )
        .into_response()
}

#[allow(clippy::too_many_arguments)]
async fn finalize_asked_files(
    items: Vec<(String, u64, PathBuf)>,
    default_dir: PathBuf,
    sender_name: String,
    notifications: bool,
    tr: &'static Strings,
    history: TransferHistory,
    ui_tx: broadcast::Sender<()>,
) {
    let _ = fs::create_dir_all(&default_dir).await;

    if items.len() == 1 {
        let (filename, bytes, staged_path) = &items[0];
        let title = format!("{} {sender_name}", tr.dialog_save_file_from);
        let picked = rfd::AsyncFileDialog::new()
            .set_title(&title)
            .set_directory(&default_dir)
            .set_file_name(filename)
            .save_file()
            .await;

        let Some(handle) = picked else {
            info!("Użytkownik anulował zapis pliku '{filename}' od '{sender_name}'");
            let _ = fs::remove_file(staged_path).await;
            return;
        };

        let dest = handle.path().to_path_buf();
        match move_file_with_fallback(staged_path, &dest).await {
            Ok(()) => {
                let final_name = dest
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| filename.clone());
                info!("Zapisano plik '{final_name}' w {}", dest.display());
                history.record(HistoryEntry::new(
                    TransferDirection::Received,
                    TransferKind::File,
                    final_name.clone(),
                    *bytes,
                    sender_name.clone(),
                    Some(dest),
                    None,
                ));
                let _ = ui_tx.send(());
                if notifications {
                    let notif_title = tr.notif_saved_file_title;
                    let body = format!(
                        "{final_name} ({}) {} {sender_name}",
                        format_bytes(*bytes),
                        tr.msg_from_word
                    );
                    tokio::task::spawn_blocking(move || {
                        send_notification(notif_title, &body)
                    });
                }
            }
            Err(e) => {
                error!("Nie udało się przenieść pliku do {}: {e}", dest.display());
                let _ = fs::remove_file(staged_path).await;
            }
        }
    } else if !items.is_empty() {
        let title = format!(
            "{} ({} {} {} {sender_name})",
            tr.dialog_save_files_from,
            items.len(),
            tr.msg_files_word,
            tr.msg_from_word
        );
        let picked = rfd::AsyncFileDialog::new()
            .set_title(&title)
            .set_directory(&default_dir)
            .pick_folder()
            .await;

        let Some(folder_handle) = picked else {
            info!("Użytkownik anulował zapis {} plików od '{sender_name}'", items.len());
            for (_, _, staged) in items {
                let _ = fs::remove_file(&staged).await;
            }
            return;
        };

        let chosen_dir = folder_handle.path().to_path_buf();
        let mut saved_count = 0usize;
        let mut total_bytes = 0u64;

        for (filename, bytes, staged_path) in items {
            let dest = unique_path_in_dir(&chosen_dir, &filename);
            if let Err(e) = move_file_with_fallback(&staged_path, &dest).await {
                error!("Błąd przenoszenia pliku '{filename}': {e}");
                let _ = fs::remove_file(&staged_path).await;
                continue;
            }
            saved_count += 1;
            total_bytes += bytes;
            let final_name = dest
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or(filename);
            history.record(HistoryEntry::new(
                TransferDirection::Received,
                TransferKind::File,
                final_name,
                bytes,
                sender_name.clone(),
                Some(dest),
                None,
            ));
        }

        let _ = ui_tx.send(());
        if notifications && saved_count > 0 {
            let notif_title = tr.notif_saved_files_title;
            let body = format!(
                "{saved_count} {} ({}) {} {sender_name}",
                tr.msg_files_word,
                format_bytes(total_bytes),
                tr.msg_from_word
            );
            tokio::task::spawn_blocking(move || {
                send_notification(notif_title, &body)
            });
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn finalize_asked_folder(
    staged_dir: PathBuf,
    wanted_name: String,
    files_count: u64,
    total_bytes: u64,
    default_dir: PathBuf,
    sender_name: String,
    notifications: bool,
    tr: &'static Strings,
    history: TransferHistory,
    ui_tx: broadcast::Sender<()>,
) {
    let _ = fs::create_dir_all(&default_dir).await;
    let title = format!(
        "{} '{wanted_name}' {} {sender_name}",
        tr.dialog_save_folder_from, tr.msg_from_word
    );
    let picked = rfd::AsyncFileDialog::new()
        .set_title(&title)
        .set_directory(&default_dir)
        .pick_folder()
        .await;

    let Some(folder_handle) = picked else {
        info!("Użytkownik anulował zapis folderu '{wanted_name}' od '{sender_name}'");
        let _ = fs::remove_dir_all(&staged_dir).await;
        return;
    };

    let parent = folder_handle.path().to_path_buf();
    let dest = unique_dir_path(&parent, &wanted_name);

    match move_dir_with_fallback(&staged_dir, &dest).await {
        Ok(()) => {
            let final_name = dest
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or(wanted_name);
            info!("Zapisano folder '{final_name}' w {}", dest.display());
            history.record(HistoryEntry::new(
                TransferDirection::Received,
                TransferKind::Folder,
                final_name.clone(),
                total_bytes,
                sender_name.clone(),
                Some(dest),
                None,
            ));
            let _ = ui_tx.send(());
            if notifications {
                let notif_title = tr.notif_saved_folder_title;
                let body = format!(
                    "{final_name}/ ({files_count} {}, {}) {} {sender_name}",
                    tr.msg_files_word,
                    format_bytes(total_bytes),
                    tr.msg_from_word
                );
                tokio::task::spawn_blocking(move || {
                    send_notification(notif_title, &body)
                });
            }
        }
        Err(e) => {
            error!("Nie udało się przenieść folderu do {}: {e}", dest.display());
            let _ = fs::remove_dir_all(&staged_dir).await;
        }
    }
}

async fn ensure_private_staging_dir() -> std::io::Result<PathBuf> {
    let dir = Config::staging_dir();
    fs::create_dir_all(&dir).await?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).await?;
    }
    Ok(dir)
}

async fn move_file_with_fallback(src: &Path, dst: &Path) -> std::io::Result<()> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).await?;
    }
    match fs::rename(src, dst).await {
        Ok(()) => Ok(()),
        Err(_) => {
            fs::copy(src, dst).await?;
            let _ = fs::remove_file(src).await;
            Ok(())
        }
    }
}

async fn move_dir_with_fallback(src: &Path, dst: &Path) -> std::io::Result<()> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).await?;
    }
    match fs::rename(src, dst).await {
        Ok(()) => Ok(()),
        Err(_) => {
            let src_c = src.to_path_buf();
            let dst_c = dst.to_path_buf();
            tokio::task::spawn_blocking(move || copy_dir_recursive(&src_c, &dst_c))
                .await
                .map_err(std::io::Error::other)??;
            let _ = fs::remove_dir_all(src).await;
            Ok(())
        }
    }
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let dst_path = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &dst_path)?;
        } else if ty.is_file() {
            std::fs::copy(entry.path(), dst_path)?;
        }
    }
    Ok(())
}

/// Bezpiecznie rozpakowuje archiwum TAR do `dest_dir`, blokując wszelkie próby TarSlip / path traversal.
fn unpack_tar_safely<R: std::io::Read>(reader: R, dest_dir: &Path) -> Result<(u64, u64), String> {
    let mut archive = tar::Archive::new(reader);
    let mut files_count: u64 = 0;
    let mut total_bytes: u64 = 0;

    let entries = archive
        .entries()
        .map_err(|e| format!("Błąd odczytu archiwum TAR: {e}"))?;

    for entry_res in entries {
        let mut entry = entry_res.map_err(|e| format!("Błąd wpisu TAR: {e}"))?;
        let raw_path = entry
            .path()
            .map_err(|e| format!("Nieprawidłowa ścieżka w TAR: {e}"))?;

        let mut clean_rel = PathBuf::new();
        for comp in raw_path.components() {
            match comp {
                Component::Normal(part) => clean_rel.push(part),
                Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err(format!(
                        "Odrzucono niebezpieczną ścieżkę w archiwum: {}",
                        raw_path.display()
                    ));
                }
            }
        }

        if clean_rel.as_os_str().is_empty() {
            continue;
        }

        let out_path = dest_dir.join(&clean_rel);
        let entry_type = entry.header().entry_type();

        if entry_type.is_dir() {
            std::fs::create_dir_all(&out_path)
                .map_err(|e| format!("Błąd tworzenia katalogu {}: {e}", out_path.display()))?;
        } else if entry_type.is_file() {
            if let Some(parent) = out_path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| {
                    format!("Błąd tworzenia podkatalogu {}: {e}", parent.display())
                })?;
            }
            let mut out_file = std::fs::File::create(&out_path)
                .map_err(|e| format!("Błąd tworzenia pliku {}: {e}", out_path.display()))?;
            let copied = std::io::copy(&mut entry, &mut out_file)
                .map_err(|e| format!("Błąd zapisu pliku {}: {e}", out_path.display()))?;
            #[cfg(unix)]
            if let Ok(mode) = entry.header().mode()
                && (mode & 0o111) != 0
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = out_file.set_permissions(std::fs::Permissions::from_mode(0o755));
            }
            files_count += 1;
            total_bytes += copied;
        } else {
            // Ignorujemy symlinki / urządzenia ze względów bezpieczeństwa
            warn!("Pominięto nieobsługiwany typ wpisu TAR: {}", raw_path.display());
        }
    }

    Ok((files_count, total_bytes))
}

async fn handle_raw_stream_upload(
    body: Body,
    download_dir: &Path,
    raw_filename: &str,
) -> Result<Vec<SavedFileInfo>, (StatusCode, String)> {
    let clean_name = sanitize_filename(raw_filename);
    let (mut file, dest_path) = create_unique_file(download_dir, &clean_name)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("Błąd tworzenia pliku: {e}")))?;

    let mut stream = body.into_data_stream();
    let mut total_bytes: u64 = 0;

    while let Some(chunk_res) = stream.next().await {
        let chunk = match chunk_res {
            Ok(c) => c,
            Err(e) => {
                drop(file);
                let _ = fs::remove_file(&dest_path).await;
                return Err((StatusCode::BAD_REQUEST, format!("Błąd strumienia danych: {e}")));
            }
        };

        if let Err(e) = file.write_all(&chunk).await {
            drop(file);
            let _ = fs::remove_file(&dest_path).await;
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Błąd zapisu na dysk: {e}"),
            ));
        }
        total_bytes += chunk.len() as u64;
    }

    if let Err(e) = file.flush().await {
        drop(file);
        let _ = fs::remove_file(&dest_path).await;
        return Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Błąd opróżniania bufora pliku: {e}"),
        ));
    }

    let final_name = dest_path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or(clean_name);

    Ok(vec![SavedFileInfo {
        filename: final_name,
        bytes: total_bytes,
        path: dest_path,
    }])
}

async fn handle_multipart_upload(
    req: Request<Body>,
    state: &AppState,
    download_dir: &Path,
) -> Result<Vec<SavedFileInfo>, (StatusCode, String)> {
    let mut multipart = Multipart::from_request(req, state)
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("Nieprawidłowe żądanie multipart: {e}")))?;

    let mut saved = Vec::new();

    while let Some(mut field) = multipart
        .next_field()
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("Błąd odczytu pola multipart: {e}")))?
    {
        let raw_name = field
            .file_name()
            .map(ToOwned::to_owned)
            .or_else(|| field.name().map(ToOwned::to_owned))
            .unwrap_or_else(|| "received_file".to_string());

        let clean_name = sanitize_filename(&raw_name);
        let (mut file, dest_path) = create_unique_file(download_dir, &clean_name)
            .await
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("Błąd tworzenia pliku: {e}")))?;

        let mut total_bytes: u64 = 0;
        loop {
            match field.chunk().await {
                Ok(Some(chunk)) => {
                    if let Err(e) = file.write_all(&chunk).await {
                        drop(file);
                        let _ = fs::remove_file(&dest_path).await;
                        return Err((
                            StatusCode::INTERNAL_SERVER_ERROR,
                            format!("Błąd zapisu na dysk: {e}"),
                        ));
                    }
                    total_bytes += chunk.len() as u64;
                }
                Ok(None) => break,
                Err(e) => {
                    drop(file);
                    let _ = fs::remove_file(&dest_path).await;
                    return Err((StatusCode::BAD_REQUEST, format!("Błąd chunka multipart: {e}")));
                }
            }
        }

        if let Err(e) = file.flush().await {
            drop(file);
            let _ = fs::remove_file(&dest_path).await;
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Błąd zapisu pliku: {e}"),
            ));
        }

        let final_name = dest_path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or(clean_name);

        saved.push(SavedFileInfo {
            filename: final_name,
            bytes: total_bytes,
            path: dest_path,
        });
    }

    if saved.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            "Żądanie multipart nie zawiera żadnego pliku".to_string(),
        ));
    }

    Ok(saved)
}

fn decode_header(headers: &HeaderMap, name: &str) -> Option<String> {
    let raw = headers.get(name)?.to_str().ok()?;
    let decoded = percent_decode_str(raw).decode_utf8_lossy().trim().to_string();
    Some(decoded)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Usuwa ścieżki katalogowe i niedozwolone znaki, chroniąc przed path traversal.
pub fn sanitize_filename(raw: &str) -> String {
    let base = raw
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .replace('\0', "");
    let trimmed = base.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        "received_file".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Tworzy unikalny plik bez nadpisywania istniejących: `zdjecie.jpg` -> `zdjecie_1.jpg`, `zdjecie_2.jpg`, itd.
async fn create_unique_file(dir: &Path, filename: &str) -> std::io::Result<(File, PathBuf)> {
    let (stem, ext) = split_stem_ext(filename);
    let mut counter: u64 = 0;

    loop {
        let candidate_name = if counter == 0 {
            filename.to_string()
        } else if let Some(ref ext) = ext {
            format!("{stem}_{counter}.{ext}")
        } else {
            format!("{stem}_{counter}")
        };

        let candidate_path = dir.join(&candidate_name);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate_path)
            .await
        {
            Ok(file) => return Ok((file, candidate_path)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                counter += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

fn unique_path_in_dir(dir: &Path, filename: &str) -> PathBuf {
    let (stem, ext) = split_stem_ext(filename);
    let mut counter: u64 = 0;
    loop {
        let candidate_name = if counter == 0 {
            filename.to_string()
        } else if let Some(ref ext) = ext {
            format!("{stem}_{counter}.{ext}")
        } else {
            format!("{stem}_{counter}")
        };
        let candidate = dir.join(&candidate_name);
        if !candidate.exists() {
            return candidate;
        }
        counter += 1;
    }
}

fn unique_dir_path(parent: &Path, folder_name: &str) -> PathBuf {
    let mut counter: u64 = 0;
    loop {
        let candidate_name = if counter == 0 {
            folder_name.to_string()
        } else {
            format!("{folder_name}_{counter}")
        };
        let candidate = parent.join(&candidate_name);
        if !candidate.exists() {
            return candidate;
        }
        counter += 1;
    }
}

/// Tworzy unikalny katalog atomowo bez nadpisywania istniejących: `projekt` -> `projekt_1`, `projekt_2`, ...
async fn create_unique_dir(parent: &Path, folder_name: &str) -> std::io::Result<PathBuf> {
    let mut counter: u64 = 0;
    loop {
        let candidate_name = if counter == 0 {
            folder_name.to_string()
        } else {
            format!("{folder_name}_{counter}")
        };
        let candidate_path = parent.join(&candidate_name);
        match fs::create_dir(&candidate_path).await {
            Ok(()) => return Ok(candidate_path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                counter += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

fn split_stem_ext(filename: &str) -> (String, Option<String>) {
    if let Some(rest) = filename.strip_prefix('.')
        && !rest.contains('.')
    {
        return (filename.to_string(), None);
    }
    match filename.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => {
            (stem.to_string(), Some(ext.to_string()))
        }
        _ => (filename.to_string(), None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_path_traversal() {
        assert_eq!(sanitize_filename("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_filename("C:\\Users\\test\\plik.txt"), "plik.txt");
        assert_eq!(sanitize_filename(".."), "received_file");
        assert_eq!(sanitize_filename(""), "received_file");
        assert_eq!(sanitize_filename("zdjęcie ąęć.jpg"), "zdjęcie ąęć.jpg");
    }

    #[test]
    fn splits_stem_and_extension() {
        assert_eq!(
            split_stem_ext("zdjecie.jpg"),
            ("zdjecie".to_string(), Some("jpg".to_string()))
        );
        assert_eq!(
            split_stem_ext("archive.tar.gz"),
            ("archive.tar".to_string(), Some("gz".to_string()))
        );
        assert_eq!(split_stem_ext("README"), ("README".to_string(), None));
        assert_eq!(split_stem_ext(".env"), (".env".to_string(), None));
    }

    #[test]
    fn unpack_tar_safely_extracts_valid_and_rejects_traversal() {
        let mut tar_buf = Vec::new();
        {
            let mut builder = tar::Builder::new(&mut tar_buf);
            let data = b"hello world";
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            builder
                .append_data(&mut header, "sub/test.sh", &data[..])
                .unwrap();

            let mut link_header = tar::Header::new_gnu();
            link_header.set_entry_type(tar::EntryType::Symlink);
            link_header.set_size(0);
            link_header.set_cksum();
            builder
                .append_link(&mut link_header, "sub/evil_link", "/etc/passwd")
                .unwrap();
            builder.finish().unwrap();
        }

        let tmp = std::env::temp_dir().join(format!("landrop-tar-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let (count, bytes) = unpack_tar_safely(&tar_buf[..], &tmp).unwrap();
        assert_eq!(count, 1);
        assert_eq!(bytes, 11);
        assert_eq!(
            std::fs::read_to_string(tmp.join("sub/test.sh")).unwrap(),
            "hello world"
        );
        assert!(!tmp.join("sub/evil_link").exists());

        // Próba path traversal (`../escape.txt`) w surowym nagłówku TAR musi zostać odrzucona
        let mut bad_tar = vec![0u8; 1536];
        {
            let mut header = tar::Header::new_gnu();
            let path_bytes = b"../escape.txt";
            header.as_gnu_mut().unwrap().name[..path_bytes.len()].copy_from_slice(path_bytes);
            header.set_entry_type(tar::EntryType::Regular);
            header.set_size(4);
            header.set_mode(0o644);
            header.set_cksum();
            bad_tar[..512].copy_from_slice(header.as_bytes());
            bad_tar[512..516].copy_from_slice(b"evil");
        }
        let err = unpack_tar_safely(&bad_tar[..], &tmp).unwrap_err();
        assert!(err.contains("Odrzucono niebezpieczną ścieżkę"));

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
