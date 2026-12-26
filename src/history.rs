use crate::config::Config;
use chrono::{DateTime, Local, Utc};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, RwLock};
use tracing::{error, info, warn};

const MAX_HISTORY_ENTRIES: usize = 25;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransferDirection {
    Sent,
    Received,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransferKind {
    File,
    Folder,
    ClipboardText,
    ClipboardImage,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: String,
    pub timestamp: DateTime<Utc>,
    pub direction: TransferDirection,
    pub kind: TransferKind,
    pub name: String,
    pub bytes: u64,
    pub peer_name: String,
    #[serde(default)]
    pub local_path: Option<PathBuf>,
    #[serde(default)]
    pub clipboard_text: Option<String>,
}

impl HistoryEntry {
    pub fn new(
        direction: TransferDirection,
        kind: TransferKind,
        name: String,
        bytes: u64,
        peer_name: String,
        local_path: Option<PathBuf>,
        clipboard_text: Option<String>,
    ) -> Self {
        let now = Utc::now();
        let id = format!(
            "{}-{}",
            now.timestamp_nanos_opt().unwrap_or(0),
            name.len()
        );
        Self {
            id,
            timestamp: now,
            direction,
            kind,
            name,
            bytes,
            peer_name,
            local_path,
            clipboard_text,
        }
    }

    pub fn formatted_time(&self) -> String {
        let local: DateTime<Local> = self.timestamp.with_timezone(&Local);
        local.format("%H:%M").to_string()
    }

    pub fn direction_symbol(&self) -> &'static str {
        match self.direction {
            TransferDirection::Sent => "↑",
            TransferDirection::Received => "↓",
        }
    }

    pub fn kind_badge(&self) -> &'static str {
        match self.kind {
            TransferKind::File => "Plik",
            TransferKind::Folder => "Folder",
            TransferKind::ClipboardText => "Schowek",
            TransferKind::ClipboardImage => "Obraz",
        }
    }

    pub fn menu_label(&self, formatted_size: &str) -> String {
        let preview = truncate_chars(&self.name, 28);
        match self.kind {
            TransferKind::ClipboardText => {
                format!(
                    "{} [{}] \"{}\" • {} ({})",
                    self.direction_symbol(),
                    self.formatted_time(),
                    preview,
                    self.peer_name,
                    formatted_size
                )
            }
            TransferKind::ClipboardImage => {
                format!(
                    "{} [{}] Obraz: {} • {} ({})",
                    self.direction_symbol(),
                    self.formatted_time(),
                    preview,
                    self.peer_name,
                    formatted_size
                )
            }
            TransferKind::Folder => {
                format!(
                    "{} [{}] {}/ ({}) • {}",
                    self.direction_symbol(),
                    self.formatted_time(),
                    preview,
                    formatted_size,
                    self.peer_name
                )
            }
            TransferKind::File => {
                format!(
                    "{} [{}] {} ({}) • {}",
                    self.direction_symbol(),
                    self.formatted_time(),
                    preview,
                    formatted_size,
                    self.peer_name
                )
            }
        }
    }
}

#[derive(Clone)]
pub struct TransferHistory {
    entries: Arc<RwLock<Vec<HistoryEntry>>>,
    path: PathBuf,
}

impl TransferHistory {
    pub fn load() -> Self {
        Self::load_from(Config::config_dir().join("history.json"))
    }

    pub fn load_from(path: PathBuf) -> Self {
        let entries = match fs::read_to_string(&path) {
            Ok(raw) => serde_json::from_str::<Vec<HistoryEntry>>(&raw).unwrap_or_else(|e| {
                warn!("Nie udało się sparsować historii {}: {e}", path.display());
                Vec::new()
            }),
            Err(_) => Vec::new(),
        };
        Self {
            entries: Arc::new(RwLock::new(entries)),
            path,
        }
    }

    pub fn record(&self, entry: HistoryEntry) {
        if let Ok(mut list) = self.entries.write() {
            list.insert(0, entry);
            if list.len() > MAX_HISTORY_ENTRIES {
                list.truncate(MAX_HISTORY_ENTRIES);
            }
            self.persist_locked(&list);
        }
    }

    pub fn list(&self) -> Vec<HistoryEntry> {
        self.entries
            .read()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn clear(&self) {
        if let Ok(mut list) = self.entries.write() {
            list.clear();
            self.persist_locked(&list);
        }
    }

    pub fn last_peer_name(&self) -> Option<String> {
        self.entries
            .read()
            .ok()
            .and_then(|g| g.first().map(|e| e.peer_name.clone()))
    }

    fn persist_locked(&self, list: &[HistoryEntry]) {
        if let Some(parent) = self.path.parent()
            && let Err(e) = fs::create_dir_all(parent)
        {
            warn!("Nie udało się utworzyć katalogu historii: {e}");
            return;
        }
        match serde_json::to_string_pretty(list) {
            Ok(json) => {
                if let Err(e) = fs::write(&self.path, json) {
                    warn!("Nie udało się zapisać historii {}: {e}", self.path.display());
                }
            }
            Err(e) => warn!("Błąd serializacji historii: {e}"),
        }
    }
}

/// Aktywuje wpis z historii: otwiera/pokazuje plik/folder lub kopiuje ponownie schowek.
pub fn activate_history_entry(entry: &HistoryEntry) -> Result<String, String> {
    match entry.kind {
        TransferKind::ClipboardText => {
            if let Some(ref text) = entry.clipboard_text {
                crate::clipboard::set_text(text)?;
                return Ok("Skopiowano tekst ponownie do schowka".to_string());
            }
            Err("Brak zapisanej treści schowka".to_string())
        }
        TransferKind::ClipboardImage => {
            if let Some(ref path) = entry.local_path
                && path.exists()
            {
                let png = fs::read(path).map_err(|e| format!("Błąd odczytu obrazu: {e}"))?;
                crate::clipboard::set_image_png(&png)?;
                return Ok("Skopiowano obraz ponownie do schowka".to_string());
            }
            Err("Zapisany obraz nie jest już dostępny".to_string())
        }
        TransferKind::File | TransferKind::Folder => {
            if let Some(ref path) = entry.local_path {
                if path.exists() {
                    reveal_in_file_manager(path);
                    return Ok(format!("Otwarto {}", path.display()));
                }
                return Err(format!("Ścieżka już nie istnieje: {}", path.display()));
            }
            Err("Brak zapisanej ścieżki dla tego transferu".to_string())
        }
    }
}

pub fn reveal_in_file_manager(path: &Path) {
    info!("Pokazywanie w menedżerze plików: {}", path.display());

    #[cfg(target_os = "macos")]
    {
        let mut cmd = Command::new("open");
        if path.is_file() {
            cmd.arg("-R").arg(path);
        } else {
            cmd.arg(path);
        }
        if let Err(e) = cmd.spawn() {
            error!("Nie udało się uruchomić 'open' dla {}: {e}", path.display());
        }
    }

    #[cfg(not(target_os = "macos"))]
    {
        let target = if path.is_file() {
            path.parent().unwrap_or(path)
        } else {
            path
        };
        if let Err(e) = Command::new("xdg-open").arg(target).spawn() {
            error!(
                "Nie udało się uruchomić 'xdg-open' dla {}: {e}",
                target.display()
            );
        }
    }
}

pub fn truncate_chars(s: &str, max_chars: usize) -> String {
    let single_line = s.replace(['\r', '\n'], " ");
    let trimmed = single_line.trim();
    let count = trimmed.chars().count();
    if count <= max_chars {
        trimmed.to_string()
    } else {
        let prefix: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{prefix}…")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_records_truncates_and_persists() {
        let tmp = std::env::temp_dir().join(format!("landrop-hist-test-{}.json", std::process::id()));
        let _ = fs::remove_file(&tmp);

        let hist = TransferHistory::load_from(tmp.clone());
        for i in 0..30 {
            hist.record(HistoryEntry::new(
                TransferDirection::Sent,
                TransferKind::File,
                format!("plik_{i}.txt"),
                100 + i,
                "Mac-mini".to_string(),
                None,
                None,
            ));
        }

        let loaded = TransferHistory::load_from(tmp.clone());
        let list = loaded.list();
        assert_eq!(list.len(), MAX_HISTORY_ENTRIES);
        assert_eq!(list[0].name, "plik_29.txt");

        loaded.clear();
        assert!(loaded.list().is_empty());
        let _ = fs::remove_file(&tmp);
    }
}
