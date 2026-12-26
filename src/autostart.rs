use std::fs;
use std::path::PathBuf;
use std::process::Command;
use tracing::{info, warn};

/// Sprawdza, czy autostart aplikacji przy logowaniu do systemu jest włączony.
pub fn is_enabled() -> bool {
    #[cfg(target_os = "macos")]
    {
        macos_plist_path().is_some_and(|p| p.exists())
    }

    #[cfg(target_os = "linux")]
    {
        if let Ok(out) = Command::new("systemctl")
            .args(["--user", "is-enabled", "landrop.service"])
            .output()
            && out.status.success()
        {
            return true;
        }
        linux_desktop_autostart_path().is_some_and(|p| p.exists())
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        false
    }
}

/// Włącza lub wyłącza uruchamianie LanDrop przy starcie systemu.
pub fn set_enabled(enable: bool) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        set_enabled_macos(enable)
    }

    #[cfg(target_os = "linux")]
    {
        set_enabled_linux(enable)
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = enable;
        Err("Autostart nie jest obsługiwany na tej platformie".to_string())
    }
}

#[cfg(target_os = "macos")]
fn macos_plist_path() -> Option<PathBuf> {
    dirs::home_dir().map(|h| {
        h.join("Library")
            .join("LaunchAgents")
            .join("com.landrop.agent.plist")
    })
}

#[cfg(target_os = "macos")]
fn set_enabled_macos(enable: bool) -> Result<(), String> {
    let plist_path =
        macos_plist_path().ok_or_else(|| "Nie można określić katalogu domowego".to_string())?;
    let uid = current_uid();
    let domain = format!("gui/{uid}");

    if enable {
        let exe = std::env::current_exe()
            .map_err(|e| format!("Nie można ustalić ścieżki binarki: {e}"))?;
        if let Some(parent) = plist_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Nie udało się utworzyć {}: {e}", parent.display()))?;
        }

        let plist = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN"
  "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>com.landrop.agent</string>
    <key>ProgramArguments</key>
    <array>
        <string>{}</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <dict>
        <key>SuccessfulExit</key>
        <false/>
    </dict>
    <key>StandardOutPath</key>
    <string>/tmp/landrop.out.log</string>
    <key>StandardErrorPath</key>
    <string>/tmp/landrop.err.log</string>
</dict>
</plist>
"#,
            escape_xml(&exe.to_string_lossy())
        );

        fs::write(&plist_path, plist)
            .map_err(|e| format!("Nie udało się zapisać {}: {e}", plist_path.display()))?;

        // Wyczyść ewentualną flagę disabled po wcześniejszym wyłączeniu autostartu
        let _ = Command::new("launchctl")
            .args(["enable", &format!("{domain}/com.landrop.agent")])
            .output();

        // Zarejestruj agenta w launchd, jeśli nie jest jeszcze załadowany
        let loaded = Command::new("launchctl")
            .args(["list", "com.landrop.agent"])
            .output()
            .is_ok_and(|o| o.status.success());

        if !loaded {
            let boot = Command::new("launchctl")
                .args(["bootstrap", &domain])
                .arg(&plist_path)
                .output();
            if boot.is_err() || !boot.unwrap().status.success() {
                let _ = Command::new("launchctl")
                    .args(["load", "-w"])
                    .arg(&plist_path)
                    .output();
            }
        }

        info!("Włączono autostart macOS ({})", plist_path.display());
        Ok(())
    } else {
        if plist_path.exists() {
            // Usuwamy plik plist (wyłącza RunAtLoad przy kolejnym starcie bez zabijania bieżącej sesji)
            if let Err(e) = fs::remove_file(&plist_path) {
                return Err(format!("Nie udało się usunąć {}: {e}", plist_path.display()));
            }
            // Wyłącz usługę w launchd (disabled flag), aby nie uruchamiała się przy starcie
            if let Err(e) = Command::new("launchctl")
                .args(["disable", &format!("{domain}/com.landrop.agent")])
                .output()
            {
                warn!("Ostrzeżenie launchctl disable: {e}");
            }
        }
        info!("Wyłączono autostart macOS");
        Ok(())
    }
}

#[cfg(target_os = "macos")]
fn current_uid() -> String {
    Command::new("id")
        .arg("-u")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "501".to_string())
}

#[cfg(target_os = "linux")]
fn linux_systemd_service_path() -> Option<PathBuf> {
    dirs::home_dir().map(|h| {
        h.join(".config")
            .join("systemd")
            .join("user")
            .join("landrop.service")
    })
}

#[cfg(target_os = "linux")]
fn linux_desktop_autostart_path() -> Option<PathBuf> {
    dirs::home_dir().map(|h| h.join(".config").join("autostart").join("landrop.desktop"))
}

#[cfg(target_os = "linux")]
fn set_enabled_linux(enable: bool) -> Result<(), String> {
    let has_systemd = Command::new("systemctl")
        .args(["--user", "status"])
        .output()
        .is_ok();

    if has_systemd {
        let service_path = linux_systemd_service_path()
            .ok_or_else(|| "Nie można określić katalogu domowego".to_string())?;

        if enable {
            let exe = std::env::current_exe()
                .map_err(|e| format!("Nie można ustalić ścieżki binarki: {e}"))?;
            if let Some(parent) = service_path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("Nie udało się utworzyć {}: {e}", parent.display()))?;
            }

            let unit = format!(
                r#"[Unit]
Description=LanDrop - local LAN file, folder & clipboard transfer
After=graphical-session.target network-online.target
PartOf=graphical-session.target

[Service]
ExecStart={}
Restart=on-failure
RestartSec=3
Environment=RUST_LOG=landrop=info

[Install]
WantedBy=graphical-session.target
"#,
                exe.display()
            );

            fs::write(&service_path, unit)
                .map_err(|e| format!("Nie udało się zapisać {}: {e}", service_path.display()))?;

            let _ = Command::new("systemctl")
                .args(["--user", "daemon-reload"])
                .output();
            let res = Command::new("systemctl")
                .args(["--user", "enable", "landrop.service"])
                .output()
                .map_err(|e| format!("Błąd systemctl enable: {e}"))?;
            if !res.status.success() {
                return Err(format!(
                    "systemctl enable nie powiódł się: {}",
                    String::from_utf8_lossy(&res.stderr).trim()
                ));
            }
            info!("Włączono autostart systemd --user ({})", service_path.display());
            return Ok(());
        } else {
            let _ = Command::new("systemctl")
                .args(["--user", "disable", "landrop.service"])
                .output();
            if let Some(desktop) = linux_desktop_autostart_path() {
                let _ = fs::remove_file(desktop);
            }
            info!("Wyłączono autostart systemd --user");
            return Ok(());
        }
    }

    // Fallback XDG autostart (.desktop) dla środowisk bez systemd --user
    let desktop_path = linux_desktop_autostart_path()
        .ok_or_else(|| "Nie można określić katalogu domowego".to_string())?;
    if enable {
        let exe = std::env::current_exe()
            .map_err(|e| format!("Nie można ustalić ścieżki binarki: {e}"))?;
        if let Some(parent) = desktop_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Nie udało się utworzyć {}: {e}", parent.display()))?;
        }
        let desktop = format!(
            "[Desktop Entry]\nType=Application\nName=LanDrop\nExec={}\nX-GNOME-Autostart-enabled=true\n",
            exe.display()
        );
        fs::write(&desktop_path, desktop)
            .map_err(|e| format!("Nie udało się zapisać {}: {e}", desktop_path.display()))?;
        info!("Włączono autostart XDG ({})", desktop_path.display());
    } else if desktop_path.exists() {
        let _ = fs::remove_file(&desktop_path);
        info!("Wyłączono autostart XDG");
    }
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
fn escape_xml(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_xml_entities_for_plist() {
        assert_eq!(
            escape_xml("/Users/a&b/<landrop>\"'"),
            "/Users/a&amp;b/&lt;landrop&gt;&quot;&apos;"
        );
    }
}
