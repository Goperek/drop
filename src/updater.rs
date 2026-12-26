use crate::client::send_notification;
use crate::config::Config;
use flate2::read::GzDecoder;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Cursor, Read};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tokio::sync::watch;
use tracing::{debug, error, info, warn};

const MAX_RELEASE_ARCHIVE_BYTES: usize = 64 * 1024 * 1024; // 64 MB

static UPDATE_IN_PROGRESS: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Deserialize)]
struct GithubRelease {
    tag_name: String,
    assets: Vec<GithubAsset>,
}

#[derive(Debug, Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
}

/// Zwraca nazwę archiwum release dla bieżącej platformy.
pub fn current_platform_asset() -> Option<&'static str> {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        Some("landrop-macos-aarch64.tar.gz")
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        Some("landrop-linux-x86_64.tar.gz")
    }
    #[cfg(not(any(
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "linux", target_arch = "x86_64")
    )))]
    {
        None
    }
}

/// Parsuje tag semver (np. `"v0.4.0"` lub `"0.4.0-rc1"`) na `(major, minor, patch)`.
pub fn parse_semver(version: &str) -> Option<(u64, u64, u64)> {
    let clean = version.trim().trim_start_matches(['v', 'V']);
    let core = clean.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    match (parse_semver(current), parse_semver(candidate)) {
        (Some(cur), Some(cand)) => cand > cur,
        _ => false,
    }
}

/// Uruchamia zadanie w tle sprawdzające nowe wydania na GitHub Releases po starcie oraz cyklicznie.
pub fn spawn_background_updater(
    rt_handle: &tokio::runtime::Handle,
    config: Arc<RwLock<Config>>,
    restart_flag: Arc<AtomicBool>,
    shutdown_tx: watch::Sender<bool>,
) {
    let mut shutdown_rx = shutdown_tx.subscribe();
    rt_handle.spawn(async move {
        // Pierwsze sprawdzenie 15 sekund po starcie, aby nie spowalniać uruchamiania
        tokio::select! {
            _ = shutdown_rx.wait_for(|v| *v) => return,
            _ = tokio::time::sleep(Duration::from_secs(15)) => {}
        }

        loop {
            let (enabled, interval_mins) = config
                .read()
                .map(|c| (c.updates.auto_update, c.updates.check_interval_mins.max(5)))
                .unwrap_or((true, 60));

            if enabled {
                check_and_update(
                    config.clone(),
                    false,
                    restart_flag.clone(),
                    shutdown_tx.clone(),
                )
                .await;
            }

            tokio::select! {
                _ = shutdown_rx.wait_for(|v| *v) => break,
                _ = tokio::time::sleep(Duration::from_secs(interval_mins * 60)) => {}
            }
        }
    });
}

/// Sprawdza GitHub Releases; jeśli dostępna jest nowsza wersja, pobiera ją, weryfikuje SHA-256,
/// atomowo podmienia binarkę i inicjuje czysty restart aplikacji.
pub async fn check_and_update(
    config: Arc<RwLock<Config>>,
    manual: bool,
    restart_flag: Arc<AtomicBool>,
    shutdown_tx: watch::Sender<bool>,
) {
    if UPDATE_IN_PROGRESS
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        debug!("Sprawdzanie aktualizacji jest już w toku");
        return;
    }

    let result = run_update_check(&config).await;
    UPDATE_IN_PROGRESS.store(false, Ordering::SeqCst);

    let notifications = config
        .read()
        .map(|c| c.device.notifications)
        .unwrap_or(true);

    match result {
        Ok(Some(new_tag)) => {
            info!("Zaktualizowano LanDrop do {new_tag} – inicjowanie restartu...");
            if notifications {
                let body = format!("Zainstalowano {new_tag} – ponowne uruchamianie...");
                tokio::task::spawn_blocking(move || {
                    send_notification("LanDrop – aktualizacja", &body);
                })
                .await
                .ok();
            }
            restart_flag.store(true, Ordering::SeqCst);
            let _ = shutdown_tx.send(true);
        }
        Ok(None) => {
            debug!("LanDrop jest aktualny (v{})", env!("CARGO_PKG_VERSION"));
            if manual && notifications {
                let body = format!("Masz już najnowszą wersję (v{})", env!("CARGO_PKG_VERSION"));
                tokio::task::spawn_blocking(move || {
                    send_notification("LanDrop – aktualny", &body);
                });
            }
        }
        Err(err) => {
            if manual {
                warn!("Sprawdzanie aktualizacji nie powiodło się: {err}");
                if notifications {
                    let body = err;
                    tokio::task::spawn_blocking(move || {
                        send_notification("LanDrop – błąd aktualizacji", &body);
                    });
                }
            } else {
                debug!("Automatyczne sprawdzenie aktualizacji nie powiodło się: {err}");
            }
        }
    }
}

async fn run_update_check(config: &Arc<RwLock<Config>>) -> Result<Option<String>, String> {
    let Some(asset_name) = current_platform_asset() else {
        return Err("Automatyczne aktualizacje nie są wspierane na tej platformie".to_string());
    };

    let repo = config
        .read()
        .map(|c| c.updates.repo.trim().to_string())
        .unwrap_or_else(|_| "Goperek/drop".to_string());
    let repo = if repo.is_empty() {
        "Goperek/drop".to_string()
    } else {
        repo
    };

    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(120))
        .user_agent(format!("LanDrop/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| format!("Błąd klienta HTTP: {e}"))?;

    let api_url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let resp = client
        .get(&api_url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("Nie udało się połączyć z GitHub API: {e}"))?;

    if !resp.status().is_success() {
        return Err(format!("GitHub API zwrócił status HTTP {}", resp.status()));
    }

    let release: GithubRelease = resp
        .json()
        .await
        .map_err(|e| format!("Błąd parsowania odpowiedzi GitHub API: {e}"))?;

    let current_ver = env!("CARGO_PKG_VERSION");
    if !is_newer_version(current_ver, &release.tag_name) {
        return Ok(None);
    }

    info!(
        "Dostępna nowa wersja LanDrop: {} (obecna: v{current_ver}) – pobieranie {asset_name}...",
        release.tag_name
    );

    let archive_asset = release
        .assets
        .iter()
        .find(|a| a.name == asset_name)
        .ok_or_else(|| format!("Brak paczki {asset_name} w wydaniu {}", release.tag_name))?;

    let checksum_name = format!("{asset_name}.sha256");
    let checksum_asset = release.assets.iter().find(|a| a.name == checksum_name);

    let archive_resp = client
        .get(&archive_asset.browser_download_url)
        .send()
        .await
        .map_err(|e| format!("Błąd pobierania {asset_name}: {e}"))?;
    if !archive_resp.status().is_success() {
        return Err(format!(
            "Pobieranie {asset_name} nie powiodło się (HTTP {})",
            archive_resp.status()
        ));
    }

    let archive_bytes = archive_resp
        .bytes()
        .await
        .map_err(|e| format!("Błąd odczytu archiwum aktualizacji: {e}"))?;
    if archive_bytes.len() > MAX_RELEASE_ARCHIVE_BYTES {
        return Err("Archiwum aktualizacji przekracza dopuszczalny rozmiar".to_string());
    }

    // Weryfikacja SHA-256 (jeśli wydanie zawiera plik .sha256)
    if let Some(cs_asset) = checksum_asset {
        let cs_resp = client
            .get(&cs_asset.browser_download_url)
            .send()
            .await
            .map_err(|e| format!("Błąd pobierania sumy kontrolnej: {e}"))?;
        if cs_resp.status().is_success() {
            let cs_text = cs_resp
                .text()
                .await
                .map_err(|e| format!("Błąd odczytu sumy kontrolnej: {e}"))?;
            let expected_hex = cs_text
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            let actual_hex = sha256_hex(&archive_bytes);
            if expected_hex.len() == 64 && actual_hex != expected_hex {
                return Err(format!(
                    "Niezgodna suma kontrolna SHA-256 (oczekiwano {expected_hex}, otrzymano {actual_hex})"
                ));
            }
            info!("Zweryfikowano sumę SHA-256 dla {asset_name}");
        }
    }

    // Rozpakowanie binarki `landrop` i atomowa podmiana `current_exe()`
    let archive_vec = archive_bytes.to_vec();
    tokio::task::spawn_blocking(move || install_binary_from_tar_gz(&archive_vec))
        .await
        .map_err(|e| format!("Błąd wątku instalacji: {e}"))??;

    Ok(Some(release.tag_name))
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

fn install_binary_from_tar_gz(tar_gz_bytes: &[u8]) -> Result<(), String> {
    let gz = GzDecoder::new(Cursor::new(tar_gz_bytes));
    let mut archive = tar::Archive::new(gz);

    let mut binary_data: Option<Vec<u8>> = None;
    let entries = archive
        .entries()
        .map_err(|e| format!("Błąd odczytu archiwum .tar.gz: {e}"))?;

    for entry_res in entries {
        let mut entry = entry_res.map_err(|e| format!("Błąd wpisu .tar.gz: {e}"))?;
        let path = entry
            .path()
            .map_err(|e| format!("Nieprawidłowa ścieżka w archiwum: {e}"))?;
        let file_name = path.file_name().and_then(|n| n.to_str());
        if file_name == Some("landrop") && entry.header().entry_type().is_file() {
            let mut buf = Vec::new();
            entry
                .read_to_end(&mut buf)
                .map_err(|e| format!("Błąd rozpakowywania binarki: {e}"))?;
            binary_data = Some(buf);
            break;
        }
    }

    let bin = binary_data
        .ok_or_else(|| "Archiwum aktualizacji nie zawiera pliku binarnego 'landrop'".to_string())?;

    let current_exe = std::env::current_exe()
        .map_err(|e| format!("Nie można ustalić ścieżki bieżącej binarki: {e}"))?;
    let parent = current_exe
        .parent()
        .unwrap_or_else(|| Path::new("/tmp"));

    let staged_path = parent.join(format!(".landrop.update.{}", std::process::id()));
    fs::write(&staged_path, &bin)
        .map_err(|e| format!("Nie udało się zapisać nowej binarki {}: {e}", staged_path.display()))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&staged_path, fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("Błąd ustawiania uprawnień +x: {e}"))?;
    }

    if let Err(e) = fs::rename(&staged_path, &current_exe) {
        let _ = fs::remove_file(&staged_path);
        return Err(format!(
            "Nie udało się podmienić binarki {}: {e}",
            current_exe.display()
        ));
    }

    info!("Podmieniono binarkę: {}", current_exe.display());
    Ok(())
}

/// Zastępuje bieżący proces nowo zainstalowaną binarką (`exec`), zachowując PID (idealne dla `launchd` i `systemd`).
pub fn relaunch_self() {
    let Ok(exe) = std::env::current_exe() else {
        error!("Nie można ustalić ścieżki binarki do restartu");
        return;
    };

    info!("Restartowanie LanDrop ({})...", exe.display());

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let err = std::process::Command::new(&exe).exec();
        error!("Nie udało się wykonać exec restartu {}: {err}", exe.display());
    }

    #[cfg(not(unix))]
    {
        if let Err(e) = std::process::Command::new(&exe).spawn() {
            error!("Nie udało się uruchomić nowej instancji {}: {e}", exe.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_semver_versions_correctly() {
        assert!(is_newer_version("0.3.0", "v0.4.0"));
        assert!(is_newer_version("0.4.0", "v0.4.1"));
        assert!(is_newer_version("0.4.9", "v1.0.0"));
        assert!(!is_newer_version("0.4.0", "v0.4.0"));
        assert!(!is_newer_version("0.4.0", "v0.3.9"));
        assert!(!is_newer_version("0.4.0", "invalid"));
    }

    #[test]
    fn sha256_computes_known_digest() {
        assert_eq!(
            sha256_hex(b"hello"),
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
    }
}
