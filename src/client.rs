use crate::config::Config;
use crate::discovery::Peer;
use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use reqwest::{Body, Client};
use std::path::Path;
use std::sync::Arc;
use tokio::fs::File;
use tokio::sync::RwLock;
use tokio_util::io::ReaderStream;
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

#[derive(Debug)]
pub struct UploadResult {
    pub file_name: String,
    pub bytes_sent: u64,
}

/// Otwiera natywne okno wyboru pliku (`rfd`) i wysyła wybrany plik strumieniem do wskazanego peera.
pub async fn pick_and_send_file(peer: Peer, config: Arc<RwLock<Config>>) {
    let title = format!("Wyślij plik do {}", peer.name);
    let picked = rfd::AsyncFileDialog::new().set_title(&title).pick_file().await;

    let Some(file_handle) = picked else {
        info!("Anulowano wybór pliku dla {}", peer.name);
        return;
    };

    let path = file_handle.path().to_path_buf();
    let cfg = config.read().await.clone();

    match send_file(&peer, &path, &cfg).await {
        Ok(res) => {
            info!(
                "Wysłano plik '{}' ({}) do {} ({}:{})",
                res.file_name,
                format_bytes(res.bytes_sent),
                peer.name,
                peer.ip,
                peer.port
            );
            if cfg.device.notifications {
                let summary = "LanDrop – wysłano plik".to_string();
                let body = format!(
                    "{} ({}) → {}",
                    res.file_name,
                    format_bytes(res.bytes_sent),
                    peer.name
                );
                tokio::task::spawn_blocking(move || send_notification(&summary, &body));
            }
        }
        Err(err) => {
            error!("Nie udało się wysłać pliku do {}: {err}", peer.name);
            if cfg.device.notifications {
                let summary = "LanDrop – błąd wysyłania".to_string();
                let body = format!("{}: {err}", peer.name);
                tokio::task::spawn_blocking(move || send_notification(&summary, &body));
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

    let stream = ReaderStream::new(file);
    let body = Body::wrap_stream(stream);

    let url = format!("http://{}:{}/upload", peer.ip, peer.port);
    let client = Client::builder()
        .build()
        .map_err(|e| format!("Błąd inicjalizacji klienta HTTP: {e}"))?;

    let encoded_filename = utf8_percent_encode(&file_name, HEADER_ENCODE_SET).to_string();
    let encoded_sender = utf8_percent_encode(&config.device.name, HEADER_ENCODE_SET).to_string();

    let mut req = client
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
        return Err("Błąd autoryzacji (niezgodny auth_token)".to_string());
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
