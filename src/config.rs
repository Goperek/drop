use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use tracing::info;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Config {
    pub device: DeviceConfig,
    pub theme: ThemeConfig,
    pub menu: MenuConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct DeviceConfig {
    pub name: String,
    pub port: u16,
    pub download_dir: String,
    pub auth_token: String,
    pub notifications: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ThemeConfig {
    pub mode: String,
    pub icon_path: String,
    pub background: String,
    pub opacity: f32,
    pub blur: bool,
    pub accent: String,
    pub text: String,
    pub border: String,
    pub corner_radius: u32,
    pub font_size: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct MenuConfig {
    pub show_ip: bool,
    pub show_open_folder: bool,
    pub send_prefix: String,
}

impl Default for DeviceConfig {
    fn default() -> Self {
        Self {
            name: default_device_name(),
            port: 8765,
            download_dir: "~/Downloads/LanDrop".to_string(),
            auth_token: String::new(),
            notifications: true,
        }
    }
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            mode: "dark".to_string(),
            icon_path: String::new(),
            background: "#18181b".to_string(),
            opacity: 0.85,
            blur: true,
            accent: "#3b82f6".to_string(),
            text: "#f4f4f5".to_string(),
            border: "#27272a".to_string(),
            corner_radius: 12,
            font_size: 13,
        }
    }
}

impl Default for MenuConfig {
    fn default() -> Self {
        Self {
            show_ip: false,
            show_open_folder: true,
            send_prefix: "Wyślij do:".to_string(),
        }
    }
}

fn default_device_name() -> String {
    if let Ok(hostname) = std::env::var("HOSTNAME") {
        let trimmed = hostname.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    if let Ok(hostname) = fs::read_to_string("/etc/hostname") {
        let trimmed = hostname.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Ok(out) = std::process::Command::new("scutil")
            .args(["--get", "ComputerName"])
            .output()
            && out.status.success()
        {
            let name = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !name.is_empty() {
                return name;
            }
        }
        "Mac-mini".to_string()
    }
    #[cfg(not(target_os = "macos"))]
    {
        "ThinkPad-T14".to_string()
    }
}

impl Config {
    /// Ścieżka do pliku konfiguracyjnego: `~/.config/landrop/config.toml` (na obu systemach).
    pub fn config_path() -> PathBuf {
        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
        home.join(".config").join("landrop").join("config.toml")
    }

    /// Wczytuje `config.toml` lub tworzy domyślny plik przy pierwszym uruchomieniu.
    pub fn load_or_create() -> Result<Self, String> {
        let path = Self::config_path();
        Self::load_or_create_at(&path)
    }

    /// Wczytuje lub tworzy domyślny config pod wskazaną ścieżką.
    pub fn load_or_create_at(path: &Path) -> Result<Self, String> {
        if !path.exists() {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("Nie udało się utworzyć katalogu {}: {e}", parent.display()))?;
            }
            let default_cfg = Self::default();
            let content = default_cfg.to_commented_toml();
            fs::write(path, content)
                .map_err(|e| format!("Nie udało się zapisać domyślnego configu {}: {e}", path.display()))?;
            info!("Utworzono domyślny plik konfiguracyjny: {}", path.display());
            return Ok(default_cfg);
        }

        Self::load_from(path)
    }

    /// Przeładowuje konfigurację z dysku.
    pub fn load_from(path: &Path) -> Result<Self, String> {
        let raw = fs::read_to_string(path)
            .map_err(|e| format!("Nie udało się odczytać {}: {e}", path.display()))?;
        let mut cfg: Config = toml::from_str(&raw)
            .map_err(|e| format!("Błąd parsowania TOML w {}: {e}", path.display()))?;

        if cfg.device.name.trim().is_empty() {
            cfg.device.name = default_device_name();
        }
        if cfg.device.port == 0 {
            cfg.device.port = 8765;
        }
        if cfg.device.download_dir.trim().is_empty() {
            cfg.device.download_dir = "~/Downloads/LanDrop".to_string();
        }

        Ok(cfg)
    }

    /// Zwraca rozwiniętą ścieżkę katalogu pobranych plików (rozwija `~`).
    pub fn resolved_download_dir(&self) -> PathBuf {
        expand_tilde(&self.device.download_dir)
    }

    /// Tworzy katalog pobranych plików jeśli nie istnieje i zwraca jego ścieżkę.
    pub fn ensure_download_dir(&self) -> io::Result<PathBuf> {
        let dir = self.resolved_download_dir();
        fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    /// Zwraca opcjonalną rozwiniętą ścieżkę do własnej ikony.
    pub fn resolved_icon_path(&self) -> Option<PathBuf> {
        let trimmed = self.theme.icon_path.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(expand_tilde(trimmed))
        }
    }

    fn to_commented_toml(&self) -> String {
        format!(
            r#"[device]
name = "{name}"                # unikalna nazwa urządzenia w LAN
port = {port}                    # wspólny port serwera HTTP
download_dir = "{download_dir}"
auth_token = "{auth_token}"                # opcjonalny wspólny token (pusty = wyłączony)
notifications = {notifications}

[theme]
mode = "{mode}"                  # "dark" | "light" | "system"
icon_path = "{icon_path}"                 # ścieżka do własnej ikony SVG/PNG (puste = wbudowana)
background = "{background}"
opacity = {opacity}
blur = {blur}
accent = "{accent}"
text = "{text}"
border = "{border}"
corner_radius = {corner_radius}
font_size = {font_size}

[menu]
show_ip = {show_ip}
show_open_folder = {show_open_folder}
send_prefix = "{send_prefix}"
"#,
            name = escape_toml_str(&self.device.name),
            port = self.device.port,
            download_dir = escape_toml_str(&self.device.download_dir),
            auth_token = escape_toml_str(&self.device.auth_token),
            notifications = self.device.notifications,
            mode = escape_toml_str(&self.theme.mode),
            icon_path = escape_toml_str(&self.theme.icon_path),
            background = escape_toml_str(&self.theme.background),
            opacity = self.theme.opacity,
            blur = self.theme.blur,
            accent = escape_toml_str(&self.theme.accent),
            text = escape_toml_str(&self.theme.text),
            border = escape_toml_str(&self.theme.border),
            corner_radius = self.theme.corner_radius,
            font_size = self.theme.font_size,
            show_ip = self.menu.show_ip,
            show_open_folder = self.menu.show_open_folder,
            send_prefix = escape_toml_str(&self.menu.send_prefix),
        )
    }
}

fn escape_toml_str(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Rozwija `~` na początku ścieżki do katalogu domowego użytkownika.
pub fn expand_tilde(path: &str) -> PathBuf {
    let trimmed = path.trim();
    if trimmed == "~" {
        return dirs::home_dir().unwrap_or_else(|| PathBuf::from("~"));
    }
    if let Some(rest) = trimmed.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }
    PathBuf::from(trimmed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_roundtrip() {
        let cfg = Config::default();
        let toml_str = cfg.to_commented_toml();
        let parsed: Config = toml::from_str(&toml_str).expect("valid default TOML");
        assert_eq!(cfg, parsed);
    }

    #[test]
    fn partial_toml_uses_defaults() {
        let partial = r#"
[device]
name = "Test-Mac"
"#;
        let parsed: Config = toml::from_str(partial).expect("valid partial TOML");
        assert_eq!(parsed.device.name, "Test-Mac");
        assert_eq!(parsed.device.port, 8765);
        assert_eq!(parsed.device.download_dir, "~/Downloads/LanDrop");
        assert!(parsed.device.notifications);
        assert_eq!(parsed.theme.mode, "dark");
        assert_eq!(parsed.menu.send_prefix, "Wyślij do:");
        assert!(parsed.menu.show_open_folder);
        assert!(!parsed.menu.show_ip);
    }

    #[test]
    fn tilde_expansion_works() {
        let expanded = expand_tilde("~/Downloads/LanDrop");
        if let Some(home) = dirs::home_dir() {
            assert_eq!(expanded, home.join("Downloads/LanDrop"));
        }
        assert_eq!(expand_tilde("/tmp/landrop"), PathBuf::from("/tmp/landrop"));
    }
}
