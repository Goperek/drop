use crate::client::{format_bytes, send_notification};
use crate::config::Config;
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
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::fs::{self, File, OpenOptions};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;
use tokio::sync::{RwLock, watch};
use tracing::{error, info, warn};

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<RwLock<Config>>,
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
struct SavedFileInfo {
    filename: String,
    bytes: u64,
}

#[derive(Serialize)]
struct ErrorResponse {
    error: String,
}

pub fn build_router(config: Arc<RwLock<Config>>) -> Router {
    let state = AppState { config };
    Router::new()
        .route("/ping", get(ping_handler))
        .route("/upload", post(upload_handler))
        // Wyłączamy domyślny limit 2 MB w Axum, aby móc streamować duże pliki prosto na dysk.
        .layer(DefaultBodyLimit::disable())
        .with_state(state)
}

/// Uruchamia serwer HTTP `axum` na porcie z konfiguracji z obsługą czystego zamknięcia.
pub async fn run_server(
    config: Arc<RwLock<Config>>,
    mut shutdown_rx: watch::Receiver<bool>,
) -> Result<(), String> {
    let port = config.read().await.device.port;
    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    let listener = TcpListener::bind(addr)
        .await
        .map_err(|e| format!("Nie udało się zbindować serwera HTTP na {addr}: {e}"))?;

    info!("Serwer HTTP LanDrop nasłuchuje na http://{addr}");

    let app = build_router(config);
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            let _ = shutdown_rx.wait_for(|v| *v).await;
            info!("Zatrzymywanie serwera HTTP...");
        })
        .await
        .map_err(|e| format!("Błąd serwera HTTP: {e}"))
}

async fn ping_handler(State(state): State<AppState>) -> Json<PingResponse> {
    let cfg = state.config.read().await;
    Json(PingResponse {
        status: "ok",
        name: cfg.device.name.clone(),
        version: env!("CARGO_PKG_VERSION"),
    })
}

async fn upload_handler(
    State(state): State<AppState>,
    req: Request<Body>,
) -> impl IntoResponse {
    let cfg = state.config.read().await.clone();
    let headers = req.headers();

    // Weryfikacja opcjonalnego tokenu autoryzacji
    if !cfg.device.auth_token.is_empty() {
        let provided = headers
            .get("x-auth-token")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if !constant_time_eq(provided.as_bytes(), cfg.device.auth_token.as_bytes()) {
            warn!("Odrzucono żądanie /upload – nieprawidłowy nagłówek X-Auth-Token");
            return (
                StatusCode::UNAUTHORIZED,
                Json(ErrorResponse {
                    error: "Unauthorized: invalid or missing X-Auth-Token".to_string(),
                }),
            )
                .into_response();
        }
    }

    let sender_name = decode_header(headers, "x-sender-name")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "nieznane urządzenie".to_string());

    let download_dir = cfg.resolved_download_dir();
    if let Err(e) = fs::create_dir_all(&download_dir).await {
        error!(
            "Nie udało się utworzyć katalogu pobranych {}: {e}",
            download_dir.display()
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
        handle_multipart_upload(req, &state, &download_dir).await
    } else {
        let raw_name = decode_header(headers, "x-file-name")
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "received_file".to_string());
        handle_raw_stream_upload(req.into_body(), &download_dir, &raw_name).await
    };

    match result {
        Ok(saved_files) => {
            for saved in &saved_files {
                info!(
                    "Odebrano plik '{}' ({}) od '{}'",
                    saved.filename,
                    format_bytes(saved.bytes),
                    sender_name
                );
                if cfg.device.notifications {
                    let title = "LanDrop – odebrano plik".to_string();
                    let body = format!(
                        "{} ({}) od {}",
                        saved.filename,
                        format_bytes(saved.bytes),
                        sender_name
                    );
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

fn split_stem_ext(filename: &str) -> (String, Option<String>) {
    // Obsługa plików zaczynających się od kropki (np. `.gitignore` -> brak rozszerzenia)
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
    use tokio::net::TcpListener;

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

    #[tokio::test]
    async fn server_ping_auth_and_conflict_avoidance() {
        let tmp_dir = std::env::temp_dir().join(format!("landrop-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp_dir).await;

        let mut cfg = Config::default();
        cfg.device.name = "TestServer".to_string();
        cfg.device.download_dir = tmp_dir.to_string_lossy().to_string();
        cfg.device.auth_token = "sekret123".to_string();
        cfg.device.notifications = false;

        let shared_cfg = Arc::new(RwLock::new(cfg));
        let app = build_router(shared_cfg);

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let client = reqwest::Client::new();

        // 1. GET /ping
        let ping = client
            .get(format!("http://{addr}/ping"))
            .send()
            .await
            .unwrap();
        assert_eq!(ping.status(), StatusCode::OK);
        let ping_json: serde_json::Value = ping.json().await.unwrap();
        assert_eq!(ping_json["name"], "TestServer");

        // 2. POST /upload bez tokenu -> 401
        let unauth = client
            .post(format!("http://{addr}/upload"))
            .header("X-File-Name", "zdjecie.jpg")
            .body("abc")
            .send()
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        // 3. Pierwszy upload -> zdjecie.jpg
        let ok1 = client
            .post(format!("http://{addr}/upload"))
            .header("X-Auth-Token", "sekret123")
            .header("X-File-Name", "zdjecie.jpg")
            .header("X-Sender-Name", "ThinkPad-T14")
            .body("pierwszy")
            .send()
            .await
            .unwrap();
        assert_eq!(ok1.status(), StatusCode::OK);

        // 4. Drugi upload z tą samą nazwą -> zdjecie_1.jpg
        let ok2 = client
            .post(format!("http://{addr}/upload"))
            .header("X-Auth-Token", "sekret123")
            .header("X-File-Name", "zdjecie.jpg")
            .body("drugi")
            .send()
            .await
            .unwrap();
        assert_eq!(ok2.status(), StatusCode::OK);

        assert_eq!(
            fs::read_to_string(tmp_dir.join("zdjecie.jpg")).await.unwrap(),
            "pierwszy"
        );
        assert_eq!(
            fs::read_to_string(tmp_dir.join("zdjecie_1.jpg"))
                .await
                .unwrap(),
            "drugi"
        );

        server_task.abort();
        let _ = fs::remove_dir_all(&tmp_dir).await;
    }
}
