use crate::config::{Config, ShortcutsConfig};
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::collections::HashMap;
use std::path::PathBuf;
use tracing::{debug, info, warn};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShortcutAction {
    OpenDropZone,
    SendClipboard,
    SendFiles,
}

impl ShortcutAction {
    #[cfg(target_os = "linux")]
    pub fn portal_id(self) -> &'static str {
        match self {
            Self::OpenDropZone => "open_drop_zone",
            Self::SendClipboard => "send_clipboard",
            Self::SendFiles => "send_files",
        }
    }

    #[cfg(target_os = "linux")]
    pub fn description(self) -> &'static str {
        match self {
            Self::OpenDropZone => "LanDrop: Otwórz / ukryj okno Drop Zone",
            Self::SendClipboard => "LanDrop: Wyślij schowek do urządzenia",
            Self::SendFiles => "LanDrop: Wyślij pliki do urządzenia",
        }
    }

    pub fn from_command(cmd: &str) -> Option<Self> {
        match cmd.trim().to_ascii_lowercase().as_str() {
            "toggle" | "open" | "dropzone" | "open_drop_zone" => Some(Self::OpenDropZone),
            "clipboard" | "send-clipboard" | "send_clipboard" => Some(Self::SendClipboard),
            "files" | "send-files" | "send_files" => Some(Self::SendFiles),
            _ => None,
        }
    }
}

/// Zarządza natywnymi globalnymi skrótami (`global-hotkey`: macOS i Linux X11).
/// Musi być tworzony i aktualizowany w głównym wątku aplikacji.
pub struct GlobalShortcutController {
    manager: Option<GlobalHotKeyManager>,
    registered: Vec<(HotKey, ShortcutAction)>,
    id_map: HashMap<u32, ShortcutAction>,
}

impl GlobalShortcutController {
    pub fn new(on_trigger: impl Fn(ShortcutAction) + Send + Sync + 'static) -> Self {
        let manager = match GlobalHotKeyManager::new() {
            Ok(m) => Some(m),
            Err(e) => {
                debug!("GlobalHotKeyManager niedostępny (np. Wayland): {e}");
                None
            }
        };

        let controller = Self {
            manager,
            registered: Vec::new(),
            id_map: HashMap::new(),
        };

        // Przekazujemy globalny callback tylko raz; mapowanie ID obsługuje `dispatch_event`
        let _ = on_trigger;
        controller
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
    /// Zwraca listę ostrzeżeń dla ewentualnych błędnych lub zajętych kombinacji.
    pub fn apply(&mut self, cfg: &ShortcutsConfig) -> Vec<String> {
        let mut warnings = Vec::new();

        let Some(ref manager) = self.manager else {
            return warnings;
        };

        // Wyrejestruj poprzednie skróty
        if !self.registered.is_empty() {
            let old_keys: Vec<HotKey> = self.registered.iter().map(|(hk, _)| *hk).collect();
            let _ = manager.unregister_all(&old_keys);
            self.registered.clear();
            self.id_map.clear();
        }

        if !cfg.enabled {
            info!("Globalne skróty klawiszowe wyłączone.");
            return warnings;
        }

        let specs = [
            (ShortcutAction::OpenDropZone, cfg.open_drop_zone.as_str()),
            (ShortcutAction::SendClipboard, cfg.send_clipboard.as_str()),
            (ShortcutAction::SendFiles, cfg.send_files.as_str()),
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
                        let msg = format!("Nie udało się zarejestrować skrótu '{trimmed}': {e}");
                        warn!("{msg}");
                        warnings.push(msg);
                    }
                },
                Err(e) => {
                    let msg = format!("Nieprawidłowy skrót '{trimmed}': {e}");
                    warn!("{msg}");
                    warnings.push(msg);
                }
            }
        }

        warnings
    }
}

/// Parsuje napis skrótu (np. `"CmdOrCtrl+Shift+D"`, `"Alt+F2"`) na `global_hotkey::hotkey::HotKey`.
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

/// Konwertuje zapis z `config.toml` do formatu XDG GlobalShortcuts (np. `"CTRL+SHIFT+d"`).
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

/// Formatuje kombinację klawiszy nagraną w egui (np. w zakładce Ustawienia).
pub fn format_egui_shortcut(mods: egui::Modifiers, key: egui::Key) -> Option<String> {
    let key_name = match key {
        egui::Key::A => "A",
        egui::Key::B => "B",
        egui::Key::C => "C",
        egui::Key::D => "D",
        egui::Key::E => "E",
        egui::Key::F => "F",
        egui::Key::G => "G",
        egui::Key::H => "H",
        egui::Key::I => "I",
        egui::Key::J => "J",
        egui::Key::K => "K",
        egui::Key::L => "L",
        egui::Key::M => "M",
        egui::Key::N => "N",
        egui::Key::O => "O",
        egui::Key::P => "P",
        egui::Key::Q => "Q",
        egui::Key::R => "R",
        egui::Key::S => "S",
        egui::Key::T => "T",
        egui::Key::U => "U",
        egui::Key::V => "V",
        egui::Key::W => "W",
        egui::Key::X => "X",
        egui::Key::Y => "Y",
        egui::Key::Z => "Z",
        egui::Key::Num0 => "0",
        egui::Key::Num1 => "1",
        egui::Key::Num2 => "2",
        egui::Key::Num3 => "3",
        egui::Key::Num4 => "4",
        egui::Key::Num5 => "5",
        egui::Key::Num6 => "6",
        egui::Key::Num7 => "7",
        egui::Key::Num8 => "8",
        egui::Key::Num9 => "9",
        egui::Key::F1 => "F1",
        egui::Key::F2 => "F2",
        egui::Key::F3 => "F3",
        egui::Key::F4 => "F4",
        egui::Key::F5 => "F5",
        egui::Key::F6 => "F6",
        egui::Key::F7 => "F7",
        egui::Key::F8 => "F8",
        egui::Key::F9 => "F9",
        egui::Key::F10 => "F10",
        egui::Key::F11 => "F11",
        egui::Key::F12 => "F12",
        egui::Key::Space => "Space",
        _ => return None,
    };

    let mut parts: Vec<&str> = Vec::new();
    if mods.mac_cmd {
        parts.push("Cmd");
    }
    if mods.ctrl {
        parts.push("Ctrl");
    }
    if mods.alt {
        parts.push("Alt");
    }
    if mods.shift {
        parts.push("Shift");
    }

    // Wymagaj przynajmniej jednego modyfikatora (chyba że to klawisz funkcyjny F1–F12)
    let is_fn_key = key_name.starts_with('F') && key_name.len() >= 2;
    if parts.is_empty() && !is_fn_key {
        return None;
    }

    parts.push(key_name);
    Some(parts.join("+"))
}

// =============================================================================
// Linux Wayland (KDE Plasma) – XDG Desktop Portal GlobalShortcuts
// =============================================================================
#[cfg(target_os = "linux")]
pub fn spawn_wayland_portal_shortcuts(
    rt_handle: &tokio::runtime::Handle,
    cfg: ShortcutsConfig,
    on_action: impl Fn(ShortcutAction) + Send + Sync + 'static,
) {
    if !cfg.enabled {
        return;
    }

    rt_handle.spawn(async move {
        use ashpd::desktop::global_shortcuts::{BindShortcutsOptions, GlobalShortcuts, NewShortcut};
        use ashpd::desktop::session::CreateSessionOptions;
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
            (ShortcutAction::OpenDropZone, &cfg.open_drop_zone),
            (ShortcutAction::SendClipboard, &cfg.send_clipboard),
            (ShortcutAction::SendFiles, &cfg.send_files),
        ];

        let mut new_shortcuts = Vec::new();
        for (action, spec) in shortcuts {
            let mut ns = NewShortcut::new(action.portal_id(), action.description());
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
    });
}

// =============================================================================
// Lokalny Unix Socket IPC (np. `landrop toggle`, `landrop send-clipboard`)
// =============================================================================
pub fn ipc_socket_path() -> PathBuf {
    if let Ok(runtime_dir) = std::env::var("XDG_RUNTIME_DIR")
        && !runtime_dir.trim().is_empty()
    {
        return PathBuf::from(runtime_dir).join("landrop.sock");
    }
    Config::config_dir().join("control.sock")
}

/// Jeśli podano subkomendę CLI (np. `landrop toggle`), wysyła ją do działającej instancji LanDrop.
/// Zwraca `Ok(true)` jeśli komenda została obsłużona i proces CLI powinien się zakończyć.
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
        println!("  landrop toggle           Otwiera/ukrywa okno Drop Zone w działającej instancji");
        println!("  landrop send-clipboard   Wysyła schowek do ostatniego/domyślnego urządzenia");
        println!("  landrop send-files       Otwiera wybór plików do wysłania");
        return Ok(true);
    }

    let Some(_) = ShortcutAction::from_command(&cmd) else {
        return Err(format!(
            "Nieznana komenda '{cmd}'. Użyj: toggle | send-clipboard | send-files"
        ));
    };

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
    let sock_path = ipc_socket_path();
    rt_handle.spawn(async move {
        if let Some(parent) = sock_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::remove_file(&sock_path);

        let listener = match tokio::net::UnixListener::bind(&sock_path) {
            Ok(l) => l,
            Err(e) => {
                warn!("Nie udało się uruchomić gniazda IPC {}: {e}", sock_path.display());
                return;
            }
        };

        info!("Gniazdo sterujące IPC aktywne: {}", sock_path.display());

        loop {
            let accepted = tokio::select! {
                _ = shutdown_rx.wait_for(|v| *v) => {
                    let _ = std::fs::remove_file(&sock_path);
                    break;
                }
                accept_res = listener.accept() => accept_res.ok(),
            };

            if let Some((mut stream, _)) = accepted {
                use tokio::io::AsyncReadExt;
                let mut buf = String::new();
                if stream.read_to_string(&mut buf).await.is_ok()
                    && let Some(action) = ShortcutAction::from_command(&buf)
                {
                    info!("Odebrano komendę IPC: {:?}", action);
                    on_action(action);
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_common_shortcuts() {
        assert!(parse_hotkey("CmdOrCtrl+Shift+D").is_ok());
        assert!(parse_hotkey("Ctrl+Alt+V").is_ok());
        assert!(parse_hotkey("Super+F5").is_ok());
        assert!(parse_hotkey("Shift").is_err());
        assert!(parse_hotkey("Ctrl+UnknownKey").is_err());
    }

    #[test]
    fn parses_cli_commands() {
        assert_eq!(
            ShortcutAction::from_command("toggle"),
            Some(ShortcutAction::OpenDropZone)
        );
        assert_eq!(
            ShortcutAction::from_command("send-clipboard"),
            Some(ShortcutAction::SendClipboard)
        );
        assert_eq!(
            ShortcutAction::from_command("send-files"),
            Some(ShortcutAction::SendFiles)
        );
        assert_eq!(ShortcutAction::from_command("nope"), None);
    }
}
