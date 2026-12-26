use crate::config::{Config, ShortcutsConfig};
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::collections::HashMap;
use std::path::PathBuf;
use tracing::{debug, info, warn};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[allow(clippy::enum_variant_names)]
pub enum ShortcutAction {
    SendFiles,
    SendFolder,
    SendClipboard,
}

impl ShortcutAction {
    #[cfg(target_os = "linux")]
    pub fn portal_id(self) -> &'static str {
        match self {
            Self::SendFiles => "send_files",
            Self::SendFolder => "send_folder",
            Self::SendClipboard => "send_clipboard",
        }
    }

    #[cfg(target_os = "linux")]
    pub fn description(self, lang: crate::i18n::Language) -> &'static str {
        let tr = crate::i18n::strings(lang);
        match self {
            Self::SendFiles => tr.shortcut_desc_files,
            Self::SendFolder => tr.shortcut_desc_folder,
            Self::SendClipboard => tr.shortcut_desc_clipboard,
        }
    }

    pub fn from_command(cmd: &str) -> Option<Self> {
        match cmd.trim().to_ascii_lowercase().as_str() {
            "files" | "send-files" | "send_files" => Some(Self::SendFiles),
            "folder" | "send-folder" | "send_folder" => Some(Self::SendFolder),
            "clipboard" | "send-clipboard" | "send_clipboard" => Some(Self::SendClipboard),
            _ => None,
        }
    }
}

/// Formatuje napis skrótu do czytelnej postaci dla bieżącego systemu (np. `⌘⇧V` na macOS, `Ctrl+Shift+V` na Linuksie).
pub fn display_shortcut(spec: &str) -> String {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    let mut out = Vec::new();
    for raw_part in trimmed.split('+') {
        let part = raw_part.trim();
        if part.is_empty() {
            continue;
        }
        let formatted = match part.to_ascii_lowercase().as_str() {
            "cmdorctrl" | "commandorcontrol" | "primary" => {
                #[cfg(target_os = "macos")]
                {
                    "⌘".to_string()
                }
                #[cfg(not(target_os = "macos"))]
                {
                    "Ctrl".to_string()
                }
            }
            "cmd" | "command" | "super" | "meta" | "win" => {
                #[cfg(target_os = "macos")]
                {
                    "⌘".to_string()
                }
                #[cfg(not(target_os = "macos"))]
                {
                    "Super".to_string()
                }
            }
            "ctrl" | "control" => {
                #[cfg(target_os = "macos")]
                {
                    "⌃".to_string()
                }
                #[cfg(not(target_os = "macos"))]
                {
                    "Ctrl".to_string()
                }
            }
            "alt" | "option" | "opt" => {
                #[cfg(target_os = "macos")]
                {
                    "⌥".to_string()
                }
                #[cfg(not(target_os = "macos"))]
                {
                    "Alt".to_string()
                }
            }
            "shift" => {
                #[cfg(target_os = "macos")]
                {
                    "⇧".to_string()
                }
                #[cfg(not(target_os = "macos"))]
                {
                    "Shift".to_string()
                }
            }
            other => other.to_ascii_uppercase(),
        };
        out.push(formatted);
    }

    #[cfg(target_os = "macos")]
    {
        out.concat()
    }
    #[cfg(not(target_os = "macos"))]
    {
        out.join("+")
    }
}

/// Zarządza natywnymi globalnymi skrótami (`global-hotkey`: macOS i Linux X11).
/// Na macOS musi być tworzony i aktualizowany w głównym wątku aplikacji.
pub struct GlobalShortcutController {
    manager: Option<GlobalHotKeyManager>,
    registered: Vec<(HotKey, ShortcutAction)>,
    id_map: HashMap<u32, ShortcutAction>,
}

impl GlobalShortcutController {
    pub fn new() -> Self {
        let manager = match GlobalHotKeyManager::new() {
            Ok(m) => Some(m),
            Err(e) => {
                debug!("GlobalHotKeyManager niedostępny (np. Wayland): {e}");
                None
            }
        };

        Self {
            manager,
            registered: Vec::new(),
            id_map: HashMap::new(),
        }
    }

    pub fn install_event_forwarder(forward: impl Fn(u32) + Send + Sync + 'static) {
        GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
            if event.state == HotKeyState::Pressed {
                forward(event.id);
            }
        }));
    }

    pub fn resolve_id(&self, id: u32) -> Option<ShortcutAction> {
        self.id_map.get(&id).copied()
    }

    /// Rejestruje (lub wyrejestrowuje) skróty zgodnie z bieżącą konfiguracją.
    pub fn apply(&mut self, cfg: &ShortcutsConfig) {
        let Some(ref manager) = self.manager else {
            return;
        };

        if !self.registered.is_empty() {
            let old_keys: Vec<HotKey> = self.registered.iter().map(|(hk, _)| *hk).collect();
            let _ = manager.unregister_all(&old_keys);
            self.registered.clear();
            self.id_map.clear();
        }

        if !cfg.enabled {
            info!("Globalne skróty klawiszowe wyłączone.");
            return;
        }

        let specs = [
            (ShortcutAction::SendFiles, cfg.send_files.as_str()),
            (ShortcutAction::SendFolder, cfg.send_folder.as_str()),
            (ShortcutAction::SendClipboard, cfg.send_clipboard.as_str()),
        ];

        for (action, spec) in specs {
            let trimmed = spec.trim();
            if trimmed.is_empty() {
                continue;
            }
            match parse_hotkey(trimmed) {
                Ok(hk) => match manager.register(hk) {
                    Ok(()) => {
                        info!("Zarejestrowano skrót {:?}: {trimmed}", action);
                        self.id_map.insert(hk.id(), action);
                        self.registered.push((hk, action));
                    }
                    Err(e) => {
                        warn!("Nie udało się zarejestrować skrótu '{trimmed}': {e}");
                    }
                },
                Err(e) => {
                    warn!("Nieprawidłowy skrót '{trimmed}': {e}");
                }
            }
        }
    }
}

/// Parsuje napis skrótu (np. `"CmdOrCtrl+Shift+V"`, `"Alt+F2"`) na `global_hotkey::hotkey::HotKey`.
pub fn parse_hotkey(spec: &str) -> Result<HotKey, String> {
    let mut mods = Modifiers::empty();
    let mut key_code: Option<Code> = None;

    for raw_part in spec.split('+') {
        let part = raw_part.trim();
        if part.is_empty() {
            continue;
        }
        match part.to_ascii_lowercase().as_str() {
            "cmdorctrl" | "commandorcontrol" | "primary" => {
                #[cfg(target_os = "macos")]
                {
                    mods |= Modifiers::META;
                }
                #[cfg(not(target_os = "macos"))]
                {
                    mods |= Modifiers::CONTROL;
                }
            }
            "cmd" | "command" | "super" | "meta" | "win" => mods |= Modifiers::META,
            "ctrl" | "control" => mods |= Modifiers::CONTROL,
            "alt" | "option" | "opt" => mods |= Modifiers::ALT,
            "shift" => mods |= Modifiers::SHIFT,
            other => {
                if key_code.is_some() {
                    return Err(format!("Więcej niż jeden klawisz główny ('{other}')"));
                }
                key_code = Some(parse_key_code(other)?);
            }
        }
    }

    let code = key_code.ok_or_else(|| "Brak klawisza głównego w skrócie".to_string())?;
    let opt_mods = if mods.is_empty() { None } else { Some(mods) };
    Ok(HotKey::new(opt_mods, code))
}

/// Konwertuje zapis z `config.toml` do formatu XDG GlobalShortcuts (np. `"CTRL+SHIFT+v"`).
#[cfg(target_os = "linux")]
pub fn to_xdg_trigger(spec: &str) -> Option<String> {
    let mut parts = Vec::new();
    let mut key: Option<String> = None;

    for raw_part in spec.split('+') {
        let part = raw_part.trim();
        if part.is_empty() {
            continue;
        }
        match part.to_ascii_lowercase().as_str() {
            "cmdorctrl" | "commandorcontrol" | "primary" | "ctrl" | "control" => {
                parts.push("CTRL".to_string())
            }
            "cmd" | "command" | "super" | "meta" | "win" => parts.push("LOGO".to_string()),
            "alt" | "option" | "opt" => parts.push("ALT".to_string()),
            "shift" => parts.push("SHIFT".to_string()),
            other => key = Some(other.to_ascii_lowercase()),
        }
    }

    let k = key?;
    parts.push(k);
    Some(parts.join("+"))
}

fn parse_key_code(key: &str) -> Result<Code, String> {
    match key {
        "a" => Ok(Code::KeyA),
        "b" => Ok(Code::KeyB),
        "c" => Ok(Code::KeyC),
        "d" => Ok(Code::KeyD),
        "e" => Ok(Code::KeyE),
        "f" => Ok(Code::KeyF),
        "g" => Ok(Code::KeyG),
        "h" => Ok(Code::KeyH),
        "i" => Ok(Code::KeyI),
        "j" => Ok(Code::KeyJ),
        "k" => Ok(Code::KeyK),
        "l" => Ok(Code::KeyL),
        "m" => Ok(Code::KeyM),
        "n" => Ok(Code::KeyN),
        "o" => Ok(Code::KeyO),
        "p" => Ok(Code::KeyP),
        "q" => Ok(Code::KeyQ),
        "r" => Ok(Code::KeyR),
        "s" => Ok(Code::KeyS),
        "t" => Ok(Code::KeyT),
        "u" => Ok(Code::KeyU),
        "v" => Ok(Code::KeyV),
        "w" => Ok(Code::KeyW),
        "x" => Ok(Code::KeyX),
        "y" => Ok(Code::KeyY),
        "z" => Ok(Code::KeyZ),
        "0" | "digit0" => Ok(Code::Digit0),
        "1" | "digit1" => Ok(Code::Digit1),
        "2" | "digit2" => Ok(Code::Digit2),
        "3" | "digit3" => Ok(Code::Digit3),
        "4" | "digit4" => Ok(Code::Digit4),
        "5" | "digit5" => Ok(Code::Digit5),
        "6" | "digit6" => Ok(Code::Digit6),
        "7" | "digit7" => Ok(Code::Digit7),
        "8" | "digit8" => Ok(Code::Digit8),
        "9" | "digit9" => Ok(Code::Digit9),
        "f1" => Ok(Code::F1),
        "f2" => Ok(Code::F2),
        "f3" => Ok(Code::F3),
        "f4" => Ok(Code::F4),
        "f5" => Ok(Code::F5),
        "f6" => Ok(Code::F6),
        "f7" => Ok(Code::F7),
        "f8" => Ok(Code::F8),
        "f9" => Ok(Code::F9),
        "f10" => Ok(Code::F10),
        "f11" => Ok(Code::F11),
        "f12" => Ok(Code::F12),
        "space" => Ok(Code::Space),
        "enter" | "return" => Ok(Code::Enter),
        "tab" => Ok(Code::Tab),
        "escape" | "esc" => Ok(Code::Escape),
        "up" | "arrowup" => Ok(Code::ArrowUp),
        "down" | "arrowdown" => Ok(Code::ArrowDown),
        "left" | "arrowleft" => Ok(Code::ArrowLeft),
        "right" | "arrowright" => Ok(Code::ArrowRight),
        "minus" | "-" => Ok(Code::Minus),
        "equal" | "=" => Ok(Code::Equal),
        "slash" | "/" => Ok(Code::Slash),
        "backslash" | "\\" => Ok(Code::Backslash),
        "comma" | "," => Ok(Code::Comma),
        "period" | "." => Ok(Code::Period),
        "semicolon" | ";" => Ok(Code::Semicolon),
        "quote" | "'" => Ok(Code::Quote),
        "backquote" | "`" => Ok(Code::Backquote),
        "bracketleft" | "[" => Ok(Code::BracketLeft),
        "bracketright" | "]" => Ok(Code::BracketRight),
        other => Err(format!("Nieobsługiwany klawisz: '{other}'")),
    }
}

// =============================================================================
// Linux Wayland (KDE Plasma) – XDG Desktop Portal GlobalShortcuts
// =============================================================================
#[cfg(target_os = "linux")]
pub fn spawn_wayland_portal_shortcuts(
    rt_handle: &tokio::runtime::Handle,
    cfg: ShortcutsConfig,
    lang: crate::i18n::Language,
    on_action: impl Fn(ShortcutAction) + Send + Sync + 'static,
) -> Option<tokio::task::JoinHandle<()>> {
    if !cfg.enabled {
        return None;
    }

    Some(rt_handle.spawn(async move {
        use ashpd::desktop::CreateSessionOptions;
        use ashpd::desktop::global_shortcuts::{BindShortcutsOptions, GlobalShortcuts, NewShortcut};
        use futures_util::StreamExt;

        let portal = match GlobalShortcuts::new().await {
            Ok(p) => p,
            Err(e) => {
                debug!("Portal GlobalShortcuts (Wayland) niedostępny: {e}");
                return;
            }
        };

        let session = match portal.create_session(CreateSessionOptions::default()).await {
            Ok(s) => s,
            Err(e) => {
                debug!("Nie udało się utworzyć sesji GlobalShortcuts: {e}");
                return;
            }
        };

        let shortcuts = [
            (ShortcutAction::SendFiles, &cfg.send_files),
            (ShortcutAction::SendFolder, &cfg.send_folder),
            (ShortcutAction::SendClipboard, &cfg.send_clipboard),
        ];

        let mut new_shortcuts = Vec::new();
        for (action, spec) in shortcuts {
            let mut ns = NewShortcut::new(action.portal_id(), action.description(lang));
            if let Some(trigger) = to_xdg_trigger(spec) {
                ns = ns.preferred_trigger(trigger.as_str());
            }
            new_shortcuts.push(ns);
        }

        if let Err(e) = portal
            .bind_shortcuts(&session, &new_shortcuts, None, BindShortcutsOptions::default())
            .await
        {
            debug!("Nie udało się zbindować skrótów w portalu GlobalShortcuts: {e}");
            return;
        }

        info!("Zarejestrowano skróty w XDG GlobalShortcuts Portal (Wayland / KDE Plasma)");

        match portal.receive_activated().await {
            Ok(mut stream) => {
                while let Some(activated) = stream.next().await {
                    if let Some(action) = ShortcutAction::from_command(activated.shortcut_id()) {
                        info!("Wyzwolono skrót GlobalShortcuts Portal: {:?}", action);
                        on_action(action);
                    }
                }
            }
            Err(e) => warn!("Błąd nasłuchiwania sygnałów GlobalShortcuts Portal: {e}"),
        }
    }))
}

// =============================================================================
// Lokalny Unix Socket IPC (np. `landrop send-files`, `landrop send-folder`, `landrop send-clipboard`)
// =============================================================================
pub fn ipc_socket_path() -> PathBuf {
    if let Ok(runtime_dir) = std::env::var("XDG_RUNTIME_DIR")
        && !runtime_dir.trim().is_empty()
    {
        return PathBuf::from(runtime_dir).join("landrop.sock");
    }
    Config::config_dir().join("control.sock")
}

/// Jeśli podano subkomendę CLI (np. `landrop send-clipboard`), wysyła ją do działającej instancji LanDrop.
#[cfg(unix)]
pub fn try_handle_cli_args() -> Result<bool, String> {
    let mut args = std::env::args().skip(1);
    let Some(cmd) = args.next() else {
        return Ok(false);
    };

    if matches!(cmd.as_str(), "-h" | "--help" | "help") {
        println!("LanDrop v{}", env!("CARGO_PKG_VERSION"));
        println!("Użycie:");
        println!("  landrop                  Uruchamia LanDrop w zasobniku systemowym");
        println!("  landrop send-files       Otwiera wybór plików do wysłania");
        println!("  landrop send-folder      Otwiera wybór folderu do wysłania");
        println!("  landrop send-clipboard   Wysyła schowek do ostatniego/domyślnego urządzenia");
        return Ok(true);
    }

    if ShortcutAction::from_command(&cmd).is_none() {
        return Err(format!(
            "Nieznana komenda '{cmd}'. Użyj: send-files | send-folder | send-clipboard"
        ));
    }

    let sock = ipc_socket_path();
    use std::io::Write;
    let mut stream = std::os::unix::net::UnixStream::connect(&sock).map_err(|e| {
        format!(
            "Nie można połączyć z działającym LanDrop ({}): {e}. Upewnij się, że aplikacja jest uruchomiona.",
            sock.display()
        )
    })?;
    writeln!(stream, "{cmd}").map_err(|e| format!("Błąd wysyłania komendy IPC: {e}"))?;
    Ok(true)
}

#[cfg(not(unix))]
pub fn try_handle_cli_args() -> Result<bool, String> {
    Ok(false)
}

#[cfg(unix)]
pub fn spawn_ipc_listener(
    rt_handle: &tokio::runtime::Handle,
    mut shutdown_rx: tokio::sync::watch::Receiver<bool>,
    on_action: impl Fn(ShortcutAction) + Send + Sync + 'static,
) {
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::io::AsyncReadExt;

    let sock_path = ipc_socket_path();
    let on_action = Arc::new(on_action);

    rt_handle.spawn(async move {
        if let Some(parent) = sock_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::remove_file(&sock_path);

        let listener = match tokio::net::UnixListener::bind(&sock_path) {
            Ok(l) => l,
            Err(e) => {
                warn!(
                    "Nie udało się uruchomić gniazda IPC {}: {e}",
                    sock_path.display()
                );
                return;
            }
        };

        let _ = std::fs::set_permissions(&sock_path, std::fs::Permissions::from_mode(0o600));
        info!("Gniazdo sterujące IPC aktywne: {}", sock_path.display());

        loop {
            let accepted = tokio::select! {
                _ = shutdown_rx.wait_for(|v| *v) => {
                    let _ = std::fs::remove_file(&sock_path);
                    break;
                }
                accept_res = listener.accept() => accept_res.ok(),
            };

            if let Some((stream, _)) = accepted {
                let cb = on_action.clone();
                tokio::spawn(async move {
                    let mut limited = stream.take(256);
                    let mut buf = String::new();
                    if let Ok(Ok(_)) =
                        tokio::time::timeout(Duration::from_secs(2), limited.read_to_string(&mut buf))
                            .await
                        && let Some(action) = ShortcutAction::from_command(&buf)
                    {
                        info!("Odebrano komendę IPC: {:?}", action);
                        cb(action);
                    }
                });
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_common_shortcuts() {
        assert!(parse_hotkey("CmdOrCtrl+Shift+F").is_ok());
        assert!(parse_hotkey("CmdOrCtrl+Shift+D").is_ok());
        assert!(parse_hotkey("Ctrl+Alt+V").is_ok());
        assert!(parse_hotkey("Super+F5").is_ok());
        assert!(parse_hotkey("Shift").is_err());
        assert!(parse_hotkey("Ctrl+UnknownKey").is_err());
    }

    #[test]
    fn parses_cli_commands() {
        assert_eq!(
            ShortcutAction::from_command("send-files"),
            Some(ShortcutAction::SendFiles)
        );
        assert_eq!(
            ShortcutAction::from_command("send-folder"),
            Some(ShortcutAction::SendFolder)
        );
        assert_eq!(
            ShortcutAction::from_command("send-clipboard"),
            Some(ShortcutAction::SendClipboard)
        );
        assert_eq!(ShortcutAction::from_command("nope"), None);
    }
}
