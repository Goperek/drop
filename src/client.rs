use crate::clipboard::{self, ClipboardPayload};
use crate::config::Config;
use crate::discovery::Peer;
use crate::history::{
    HistoryEntry, TransferDirection, TransferHistory, TransferKind, save_clipboard_image_cache,
    truncate_chars,
};
use futures_util::StreamExt;
use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use reqwest::{Body, Client};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::Duration;
use tokio::fs::File;
use tokio::sync::broadcast;
use tokio_util::io::{ReaderStream, SyncIoBridge};
use tracing::{error, info, warn};

/// Zestaw znaków kodowanych w nagłówkach HTTP (pozwala bezpiecznie przesyłać polskie znaki i spacje).
const HEADER_ENCODE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'`')
    .add(b'{')
    .add(b'}');

static HTTP_CLIENT: OnceLock<Client> = OnceLock::new();

fn http_client() -> &'static Client {
    HTTP_CLIENT.get_or_init(|| {
        Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .tcp_keepalive(Duration::from_secs(30))
            .pool_idle_timeout(Duration::from_secs(30))
            .build()
            .expect("Nie udało się utworzyć klienta HTTP")
    })
}

#[derive(Debug)]
pub struct UploadResult {
    pub file_name: String,
    pub bytes_sent: u64,
}

/// Wspólny kontekst transferów współdzielony przez zasobnik i skróty.
#[derive(Clone)]
pub struct TransferContext {
    pub config: Arc<RwLock<Config>>,
    pub history: TransferHistory,
    pub ui_tx: broadcast::Sender<()>,
}

impl TransferContext {
    pub fn config_snapshot(&self) -> Config {
        self.config
            .read()
            .map(|g| g.clone())
            .unwrap_or_default()
    }
}

/// Otwiera natywne okno wyboru wielu plików (`rfd`) i wysyła je strumieniem do wskazanego peera.
pub async fn pick_and_send_files(peer: Peer, ctx: TransferContext) {
    let tr = ctx.config_snapshot().tr();
    let title = format!("{} {}", tr.dialog_send_files_to, peer.name);
    let picked = rfd::AsyncFileDialog::new()
        .set_title(&title)
        .pick_files()
        .await;

    let Some(file_handles) = picked else {
        info!("Anulowano wybór plików dla {}", peer.name);
        return;
    };

    let paths: Vec<PathBuf> = file_handles
        .into_iter()
        .map(|h| h.path().to_path_buf())
        .collect();
    send_paths(peer, paths, ctx).await;
}

/// Otwiera natywne okno wyboru folderu (`rfd`) i wysyła cały katalog jako strumień TAR do peera.
pub async fn pick_and_send_folder(peer: Peer, ctx: TransferContext) {
    let tr = ctx.config_snapshot().tr();
    let title = format!("{} {}", tr.dialog_send_folder_to, peer.name);
    let picked = rfd::AsyncFileDialog::new()
        .set_title(&title)
        .pick_folder()
        .await;

    let Some(folder_handle) = picked else {
        info!("Anulowano wybór folderu dla {}", peer.name);
        return;
    };

    send_paths(peer, vec![folder_handle.path().to_path_buf()], ctx).await;
}

/// Wysyła dowolną listę plików i/lub folderów do wskazanego peera.
pub async fn send_paths(peer: Peer, paths: Vec<PathBuf>, ctx: TransferContext) {
    if paths.is_empty() {
        return;
    }

    let cfg = ctx.config_snapshot();
    let total_items = paths.len();
    let mut sent_ok = 0usize;
    let mut total_bytes = 0u64;
    let mut last_name = String::new();
    let mut errors: Vec<String> = Vec::new();

    for path in paths {
        if path.is_dir() {
            let folder_name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "folder".to_string());

            match send_folder(&peer, &path, &cfg).await {
                Ok(res) => {
                    sent_ok += 1;
                    total_bytes += res.bytes_sent;
                    last_name = format!("{}/", res.file_name);
                    info!(
                        "Wysłano folder '{}' ({}) do {} ({}:{})",
                        res.file_name,
                        format_bytes(res.bytes_sent),
                        peer.name,
                        peer.ip,
                        peer.port
                    );
                    ctx.history.record(HistoryEntry::new(
                        TransferDirection::Sent,
                        TransferKind::Folder,
                        res.file_name,
                        res.bytes_sent,
                        peer.name.clone(),
                        Some(path),
                        None,
                    ));
                }
                Err(err) => {
                    error!(
                        "Nie udało się wysłać folderu {} do {}: {err}",
                        path.display(),
                        peer.name
                    );
                    errors.push(format!("{folder_name}/: {err}"));
                }
            }
        } else {
            let file_name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "plik".to_string());

            match send_file(&peer, &path, &cfg).await {
                Ok(res) => {
                    sent_ok += 1;
                    total_bytes += res.bytes_sent;
                    last_name = res.file_name.clone();
                    info!(
                        "Wysłano plik '{}' ({}) do {} ({}:{})",
                        res.file_name,
                        format_bytes(res.bytes_sent),
                        peer.name,
                        peer.ip,
                        peer.port
                    );
                    ctx.history.record(HistoryEntry::new(
                        TransferDirection::Sent,
                        TransferKind::File,
                        res.file_name,
                        res.bytes_sent,
                        peer.name.clone(),
                        Some(path),
                        None,
                    ));
                }
                Err(err) => {
                    error!(
                        "Nie udało się wysłać pliku {} do {}: {err}",
                        path.display(),
                        peer.name
                    );
                    errors.push(format!("{file_name}: {err}"));
                }
            }
        }
    }

    if sent_ok > 0 {
        let _ = ctx.ui_tx.send(());
    }

    let tr = cfg.tr();
    if errors.is_empty() && sent_ok > 0 {
        let msg = if total_items == 1 {
            format!(
                "{} {last_name} ({}) → {}",
                tr.msg_sent_single,
                format_bytes(total_bytes),
                peer.name
            )
        } else {
            format!(
                "{} {sent_ok} ({}) → {}",
                tr.msg_sent_multi,
                format_bytes(total_bytes),
                peer.name
            )
        };
        if cfg.device.notifications {
            let summary = tr.notif_sent_title.to_string();
            tokio::task::spawn_blocking(move || send_notification(&summary, &msg));
        }
    } else if !errors.is_empty() {
        let joined = errors.join("; ");
        let msg = format!("{} {}: {joined}", tr.msg_send_error_prefix, peer.name);
        if cfg.device.notifications {
            let summary = tr.notif_send_error_title.to_string();
            tokio::task::spawn_blocking(move || send_notification(&summary, &msg));
        }
    }
}

/// Odczytuje aktualny schowek systemowy (tekst lub obraz) i wysyła go do wskazanego peera.
pub async fn send_clipboard(peer: Peer, ctx: TransferContext) {
    let cfg = ctx.config_snapshot();
    let tr = cfg.tr();

    let payload = match tokio::task::spawn_blocking(clipboard::read_clipboard).await {
        Ok(Ok(p)) => p,
        Ok(Err(e)) => {
            if cfg.device.notifications {
                let title = tr.notif_clipboard_title;
                tokio::task::spawn_blocking(move || send_notification(title, &e));
            }
            return;
        }
        Err(e) => {
            error!("Błąd wątku odczytu schowka: {e}");
            return;
        }
    };

    let url = format!("http://{}:{}/clipboard", peer.ip, peer.port);
    let encoded_sender = utf8_percent_encode(&cfg.device.name, HEADER_ENCODE_SET).to_string();

    let mut req = http_client()
        .post(&url)
        .header("X-Sender-Name", encoded_sender);

    if !cfg.device.auth_token.is_empty() {
        req = req.header("X-Auth-Token", &cfg.device.auth_token);
    }

    let (kind, preview, bytes_len, saved_text, image_bytes) = match payload {
        ClipboardPayload::Text(text) => {
            let len = text.len() as u64;
            let preview = truncate_chars(&text, 64);
            req = req
                .header("Content-Type", "text/plain; charset=utf-8")
                .body(text.clone());
            (TransferKind::ClipboardText, preview, len, Some(text), None)
        }
        ClipboardPayload::ImagePng {
            png_bytes,
            width,
            height,
        } => {
            let len = png_bytes.len() as u64;
            let label = format!("{width}×{height} px");
            req = req
                .header("Content-Type", "image/png")
                .body(png_bytes.clone());
            (
                TransferKind::ClipboardImage,
                label,
                len,
                None,
                Some(png_bytes),
            )
        }
    };

    let send_res = req.send().await;
    match send_res {
        Ok(resp) if resp.status().is_success() => {
            let cached_path = match image_bytes {
                Some(ref png) => save_clipboard_image_cache(png).await,
                None => None,
            };
            let msg = match kind {
                TransferKind::ClipboardImage => {
                    format!("{} ({preview}) → {}", tr.msg_sent_image, peer.name)
                }
                _ => format!("{} \"{preview}\" → {}", tr.msg_sent_clipboard, peer.name),
            };
            info!("{msg}");
            ctx.history.record(HistoryEntry::new(
                TransferDirection::Sent,
                kind,
                preview,
                bytes_len,
                peer.name.clone(),
                cached_path,
                saved_text,
            ));
            let _ = ctx.ui_tx.send(());
            if cfg.device.notifications {
                let title = tr.notif_clipboard_sent_title;
                tokio::task::spawn_blocking(move || send_notification(title, &msg));
            }
        }
        Ok(resp) => {
            let status = resp.status();
            let err_msg = if status == reqwest::StatusCode::UNAUTHORIZED {
                tr.msg_auth_error.to_string()
            } else {
                let text = resp.text().await.unwrap_or_default();
                format!("HTTP {status}: {text}")
            };
            error!("Błąd wysyłania schowka do {}: {err_msg}", peer.name);
            if cfg.device.notifications {
                let title = tr.notif_clipboard_error_title;
                let body = format!("{}: {err_msg}", peer.name);
                tokio::task::spawn_blocking(move || send_notification(title, &body));
            }
        }
        Err(e) => {
            let err_msg = format!("{url}: {e}");
            error!("Błąd połączenia z {err_msg}");
            if cfg.device.notifications {
                let title = tr.notif_clipboard_error_title;
                tokio::task::spawn_blocking(move || send_notification(title, &err_msg));
            }
        }
    }
}

/// Wysyła plik strumieniem bezpośrednio z dysku na `POST /upload` odbiorcy (bez ładowania do RAM-u).
pub async fn send_file(peer: &Peer, path: &Path, config: &Config) -> Result<UploadResult, String> {
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .ok_or_else(|| format!("Nieprawidłowa ścieżka pliku: {}", path.display()))?;

    let file = File::open(path)
        .await
        .map_err(|e| format!("Nie można otworzyć pliku {}: {e}", path.display()))?;

    let metadata = file
        .metadata()
        .await
        .map_err(|e| format!("Nie można odczytać metadanych pliku: {e}"))?;
    let file_size = metadata.len();

    let body = Body::wrap_stream(ReaderStream::new(file));

    let url = format!("http://{}:{}/upload", peer.ip, peer.port);
    let encoded_filename = utf8_percent_encode(&file_name, HEADER_ENCODE_SET).to_string();
    let encoded_sender = utf8_percent_encode(&config.device.name, HEADER_ENCODE_SET).to_string();

    let mut req = http_client()
        .post(&url)
        .header("Content-Type", "application/octet-stream")
        .header("Content-Length", file_size)
        .header("X-File-Name", encoded_filename)
        .header("X-Sender-Name", encoded_sender)
        .body(body);

    if !config.device.auth_token.is_empty() {
        req = req.header("X-Auth-Token", &config.device.auth_token);
    }

    let response = req
        .send()
        .await
        .map_err(|e| format!("Błąd połączenia z {url}: {e}"))?;

    let status = response.status();
    if status == reqwest::StatusCode::UNAUTHORIZED {
        return Err(config.tr().msg_auth_error.to_string());
    }
    if !status.is_success() {
        let text = response.text().await.unwrap_or_default();
        return Err(format!("Serwer zwrócił błąd HTTP {status}: {text}"));
    }

    Ok(UploadResult {
        file_name,
        bytes_sent: file_size,
    })
}

/// Wysyła cały katalog jako strumień TAR w locie na `POST /upload-folder` (bez pliku tymczasowego).
pub async fn send_folder(
    peer: &Peer,
    folder_path: &Path,
    config: &Config,
) -> Result<UploadResult, String> {
    let folder_name = folder_path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .ok_or_else(|| format!("Nieprawidłowa ścieżka folderu: {}", folder_path.display()))?;

    let (writer, reader) = tokio::io::duplex(256 * 1024);
    let path_for_tar = folder_path.to_path_buf();

    let tar_task = tokio::task::spawn_blocking(move || -> Result<(), String> {
        let sync_writer = SyncIoBridge::new(writer);
        let mut builder = tar::Builder::new(sync_writer);
        builder.follow_symlinks(false);
        builder
            .append_dir_all(".", &path_for_tar)
            .map_err(|e| format!("Błąd pakowania folderu: {e}"))?;
        builder
            .finish()
            .map_err(|e| format!("Błąd zamykania archiwum TAR: {e}"))?;
        Ok(())
    });

    let counter = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let counter_c = counter.clone();

    let stream = ReaderStream::new(reader).map(move |res| {
        if let Ok(ref bytes) = res {
            counter_c.fetch_add(bytes.len() as u64, std::sync::atomic::Ordering::Relaxed);
        }
        res
    });

    let url = format!("http://{}:{}/upload-folder", peer.ip, peer.port);
    let encoded_folder = utf8_percent_encode(&folder_name, HEADER_ENCODE_SET).to_string();
    let encoded_sender = utf8_percent_encode(&config.device.name, HEADER_ENCODE_SET).to_string();

    let mut req = http_client()
        .post(&url)
        .header("Content-Type", "application/x-tar")
        .header("X-Folder-Name", encoded_folder)
        .header("X-Sender-Name", encoded_sender)
        .body(Body::wrap_stream(stream));

    if !config.device.auth_token.is_empty() {
        req = req.header("X-Auth-Token", &config.device.auth_token);
    }

    let response = req
        .send()
        .await
        .map_err(|e| format!("Błąd połączenia z {url}: {e}"))?;

    let tar_res = tar_task
        .await
        .map_err(|e| format!("Błąd wątku pakowania TAR: {e}"))?;
    tar_res?;

    let status = response.status();
    if status == reqwest::StatusCode::UNAUTHORIZED {
        return Err(config.tr().msg_auth_error.to_string());
    }
    if !status.is_success() {
        let text = response.text().await.unwrap_or_default();
        return Err(format!("Serwer zwrócił błąd HTTP {status}: {text}"));
    }

    Ok(UploadResult {
        file_name: folder_name,
        bytes_sent: counter.load(std::sync::atomic::Ordering::Relaxed),
    })
}

/// Wyświetla powiadomienie systemowe przez `notify-rust`.
pub fn send_notification(summary: &str, body: &str) {
    if let Err(e) = notify_rust::Notification::new()
        .appname("LanDrop")
        .summary(summary)
        .body(body)
        .show()
    {
        warn!("Nie udało się wyświetlić powiadomienia systemowego: {e}");
    }
}

/// Formatuje rozmiar w bajtach na czytelny napis (np. `12.4 MB`).
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut size = bytes as f64;
    let mut unit_idx = 0;
    while size >= 1024.0 && unit_idx < UNITS.len() - 1 {
        size /= 1024.0;
        unit_idx += 1;
    }
    if unit_idx == 0 {
        format!("{bytes} B")
    } else {
        format!("{size:.1} {}", UNITS[unit_idx])
    }
}
