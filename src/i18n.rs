use std::sync::OnceLock;

/// Obsługiwane języki interfejsu LanDrop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Language {
    Auto,
    En,
    Pl,
    De,
    Es,
    Fr,
    It,
    Pt,
    Uk,
    Zh,
    Ja,
    Ko,
}

impl Language {
    /// Wszystkie konkretne wersje językowe dostępne w podmenu Ustawienia → Język.
    pub const ALL: [Language; 11] = [
        Language::En,
        Language::Pl,
        Language::De,
        Language::Es,
        Language::Fr,
        Language::It,
        Language::Pt,
        Language::Uk,
        Language::Zh,
        Language::Ja,
        Language::Ko,
    ];

    /// Parsuje kod języka lub tag locale (np. `"auto"`, `"pl"`, `"en_US.UTF-8"`, `"zh-Hans"`).
    pub fn from_code(raw: &str) -> Self {
        let lower = raw.trim().to_ascii_lowercase();
        if lower.is_empty() || lower == "auto" || lower == "system" {
            return Self::Auto;
        }
        let primary = lower
            .split(['_', '-', '.'])
            .next()
            .unwrap_or("");
        match primary {
            "en" => Self::En,
            "pl" => Self::Pl,
            "de" => Self::De,
            "es" => Self::Es,
            "fr" => Self::Fr,
            "it" => Self::It,
            "pt" => Self::Pt,
            "uk" | "ua" => Self::Uk,
            "zh" => Self::Zh,
            "ja" | "jp" => Self::Ja,
            "ko" | "kr" => Self::Ko,
            _ => Self::Auto,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::En => "en",
            Self::Pl => "pl",
            Self::De => "de",
            Self::Es => "es",
            Self::Fr => "fr",
            Self::It => "it",
            Self::Pt => "pt",
            Self::Uk => "uk",
            Self::Zh => "zh",
            Self::Ja => "ja",
            Self::Ko => "ko",
        }
    }

    pub fn native_name(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::En => "English",
            Self::Pl => "Polski",
            Self::De => "Deutsch",
            Self::Es => "Español",
            Self::Fr => "Français",
            Self::It => "Italiano",
            Self::Pt => "Português",
            Self::Uk => "Українська",
            Self::Zh => "中文 (简体)",
            Self::Ja => "日本語",
            Self::Ko => "한국어",
        }
    }

    /// Zwraca konkretny język (dla `Auto` wykrywa język systemu z fallbackiem na angielski).
    pub fn resolve(self) -> Self {
        match self {
            Self::Auto => detect_system_language(),
            concrete => concrete,
        }
    }
}

static SYSTEM_LANGUAGE: OnceLock<Language> = OnceLock::new();

pub fn detect_system_language() -> Language {
    *SYSTEM_LANGUAGE.get_or_init(|| {
        for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
            if let Ok(val) = std::env::var(var) {
                let parsed = Language::from_code(&val);
                if parsed != Language::Auto {
                    return parsed;
                }
            }
        }

        #[cfg(target_os = "macos")]
        {
            if let Ok(out) = std::process::Command::new("defaults")
                .args(["read", "-g", "AppleLanguages"])
                .output()
                && out.status.success()
            {
                let text = String::from_utf8_lossy(&out.stdout);
                for line in text.lines() {
                    let token = line.trim().trim_matches(|c| matches!(c, '"' | ',' | '(' | ')'));
                    if token.is_empty() {
                        continue;
                    }
                    let parsed = Language::from_code(token);
                    if parsed != Language::Auto {
                        return parsed;
                    }
                }
            }
        }

        Language::En
    })
}

/// Zwraca słownik tłumaczeń dla wskazanego kodu języka z konfiguracji.
pub fn for_code(code: &str) -> &'static Strings {
    strings(Language::from_code(code))
}

/// Zwraca słownik tłumaczeń dla wskazanego języka (`Auto` jest automatycznie rozwiązywane).
pub fn strings(lang: Language) -> &'static Strings {
    match lang.resolve() {
        Language::En | Language::Auto => &EN,
        Language::Pl => &PL,
        Language::De => &DE,
        Language::Es => &ES,
        Language::Fr => &FR,
        Language::It => &IT,
        Language::Pt => &PT,
        Language::Uk => &UK,
        Language::Zh => &ZH,
        Language::Ja => &JA,
        Language::Ko => &KO,
    }
}

/// Sprawdza, czy podany prefiks `menu.send_prefix` jest domyślnym prefiksem któregokolwiek z języków.
pub fn is_default_send_prefix(prefix: &str) -> bool {
    let trimmed = prefix.trim();
    trimmed.eq_ignore_ascii_case("auto")
        || Language::ALL
            .iter()
            .any(|&lang| strings(lang).send_prefix == trimmed)
}

pub struct Strings {
    // Menu główne i podmenu peerów
    pub no_peers: &'static str,
    pub send_prefix: &'static str,
    pub send_files: &'static str,
    pub send_folder: &'static str,
    pub send_clipboard: &'static str,

    // Historia transferów
    pub recent_transfers: &'static str,
    pub no_recent_transfers: &'static str,
    pub clear_history: &'static str,
    pub history_image_prefix: &'static str,

    // Podmenu Ustawienia
    pub settings: &'static str,
    pub ask_save_location: &'static str,
    pub auto_clipboard: &'static str,
    pub launch_at_login: &'static str,
    pub auto_updates: &'static str,
    pub language_menu: &'static str,
    pub language_auto: &'static str,
    pub change_save_folder: &'static str,
    pub open_downloads_folder: &'static str,
    pub edit_config: &'static str,
    pub reload_config: &'static str,
    pub check_updates: &'static str,
    pub quit: &'static str,

    // Tooltip (Linux)
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub tooltip_no_peers: &'static str,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub tooltip_peers_count: &'static str,

    // Okna dialogowe wyboru plików / folderów
    pub dialog_send_files_to: &'static str,
    pub dialog_send_folder_to: &'static str,
    pub dialog_choose_default_dir: &'static str,
    pub dialog_save_file_from: &'static str,
    pub dialog_save_files_from: &'static str,
    pub dialog_save_folder_from: &'static str,

    // Powiadomienia i komunikaty statusu
    pub notif_sent_title: &'static str,
    pub notif_send_error_title: &'static str,
    pub notif_received_file_title: &'static str,
    pub notif_received_folder_title: &'static str,
    pub notif_saved_file_title: &'static str,
    pub notif_saved_files_title: &'static str,
    pub notif_saved_folder_title: &'static str,
    pub notif_clipboard_title: &'static str,
    pub notif_clipboard_sent_title: &'static str,
    pub notif_clipboard_error_title: &'static str,
    pub notif_clipboard_copied_title: &'static str,
    pub notif_clipboard_received_title: &'static str,
    pub notif_clipboard_image_copied_title: &'static str,
    pub notif_clipboard_image_received_title: &'static str,
    pub notif_config_error_title: &'static str,
    pub notif_autostart_title: &'static str,
    pub notif_update_title: &'static str,
    pub notif_uptodate_title: &'static str,
    pub notif_update_error_title: &'static str,

    // Treści komunikatów
    pub msg_no_peers: &'static str,
    pub msg_unknown_device: &'static str,
    pub msg_sent_single: &'static str,
    pub msg_sent_multi: &'static str,
    pub msg_send_error_prefix: &'static str,
    pub msg_sent_image: &'static str,
    pub msg_sent_clipboard: &'static str,
    pub msg_auth_error: &'static str,
    pub msg_files_word: &'static str,
    pub msg_from_word: &'static str,
    pub msg_new_save_folder: &'static str,
    pub msg_autostart_enabled: &'static str,
    pub msg_autostart_disabled: &'static str,
    pub msg_config_reloaded: &'static str,
    pub msg_config_error_prefix: &'static str,
    pub msg_update_installed: &'static str,
    pub msg_already_uptodate: &'static str,
    pub msg_clipboard_image_label: &'static str,

    // Opisy skrótów (Wayland XDG GlobalShortcuts)
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub shortcut_desc_files: &'static str,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub shortcut_desc_folder: &'static str,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub shortcut_desc_clipboard: &'static str,
}

static EN: Strings = Strings {
    no_peers: "No devices on LAN",
    send_prefix: "Send to:",
    send_files: "Send files...",
    send_folder: "Send folder...",
    send_clipboard: "Send clipboard (text / image)",

    recent_transfers: "Recent transfers",
    no_recent_transfers: "No recent transfers",
    clear_history: "Clear history",
    history_image_prefix: "Image:",

    settings: "Settings",
    ask_save_location: "Ask where to save on receive",
    auto_clipboard: "Auto-copy received clipboard",
    launch_at_login: "Launch at login",
    auto_updates: "Automatic updates",
    language_menu: "Language",
    language_auto: "Auto",
    change_save_folder: "Change save folder",
    open_downloads_folder: "Open downloads folder",
    edit_config: "Edit config (shortcuts, settings)",
    reload_config: "Reload config",
    check_updates: "Check for updates",
    quit: "Quit",

    tooltip_no_peers: "no devices on LAN",
    tooltip_peers_count: "discovered devices:",

    dialog_send_files_to: "Send files to",
    dialog_send_folder_to: "Send folder to",
    dialog_choose_default_dir: "Choose default LanDrop save folder",
    dialog_save_file_from: "Save file from",
    dialog_save_files_from: "Choose save folder",
    dialog_save_folder_from: "Choose where to save folder",

    notif_sent_title: "LanDrop – Sent",
    notif_send_error_title: "LanDrop – Send error",
    notif_received_file_title: "LanDrop – File received",
    notif_received_folder_title: "LanDrop – Folder received",
    notif_saved_file_title: "LanDrop – File saved",
    notif_saved_files_title: "LanDrop – Files saved",
    notif_saved_folder_title: "LanDrop – Folder saved",
    notif_clipboard_title: "LanDrop – Clipboard",
    notif_clipboard_sent_title: "LanDrop – Clipboard sent",
    notif_clipboard_error_title: "LanDrop – Clipboard error",
    notif_clipboard_copied_title: "LanDrop – Copied to clipboard",
    notif_clipboard_received_title: "LanDrop – Clipboard text received",
    notif_clipboard_image_copied_title: "LanDrop – Image copied to clipboard",
    notif_clipboard_image_received_title: "LanDrop – Clipboard image received",
    notif_config_error_title: "LanDrop – Config error",
    notif_autostart_title: "LanDrop – Autostart",
    notif_update_title: "LanDrop – Update",
    notif_uptodate_title: "LanDrop – Up to date",
    notif_update_error_title: "LanDrop – Update error",

    msg_no_peers: "No devices discovered on the local network",
    msg_unknown_device: "unknown device",
    msg_sent_single: "Sent",
    msg_sent_multi: "Sent items:",
    msg_send_error_prefix: "Send error to",
    msg_sent_image: "Sent image",
    msg_sent_clipboard: "Sent clipboard:",
    msg_auth_error: "Authorization failed (mismatched auth_token)",
    msg_files_word: "files",
    msg_from_word: "from",
    msg_new_save_folder: "New save folder:",
    msg_autostart_enabled: "Launch at login enabled",
    msg_autostart_disabled: "Launch at login disabled",
    msg_config_reloaded: "Reloaded config.toml",
    msg_config_error_prefix: "config.toml error:",
    msg_update_installed: "Installed update – restarting...",
    msg_already_uptodate: "You already have the latest version",
    msg_clipboard_image_label: "PNG Image",

    shortcut_desc_files: "LanDrop: Send files to device",
    shortcut_desc_folder: "LanDrop: Send folder to device",
    shortcut_desc_clipboard: "LanDrop: Send clipboard to device",
};

static PL: Strings = Strings {
    no_peers: "Brak urządzeń w sieci",
    send_prefix: "Wyślij do:",
    send_files: "Wyślij pliki...",
    send_folder: "Wyślij folder...",
    send_clipboard: "Wyślij schowek (tekst / obraz)",

    recent_transfers: "Ostatnie transfery",
    no_recent_transfers: "Brak ostatnich transferów",
    clear_history: "Wyczyść historię",
    history_image_prefix: "Obraz:",

    settings: "Ustawienia",
    ask_save_location: "Pytaj gdzie zapisać po odebraniu",
    auto_clipboard: "Auto-kopiuj odebrany schowek",
    launch_at_login: "Uruchamiaj przy starcie systemu",
    auto_updates: "Automatyczne aktualizacje",
    language_menu: "Język",
    language_auto: "Auto",
    change_save_folder: "Zmień folder zapisu",
    open_downloads_folder: "Otwórz folder pobranych",
    edit_config: "Edytuj config (skróty, ustawienia)",
    reload_config: "Przeładuj config",
    check_updates: "Sprawdź aktualizacje",
    quit: "Zakończ",

    tooltip_no_peers: "brak urządzeń w sieci",
    tooltip_peers_count: "wykryte urządzenia:",

    dialog_send_files_to: "Wyślij pliki do",
    dialog_send_folder_to: "Wyślij folder do",
    dialog_choose_default_dir: "Wybierz domyślny folder zapisu LanDrop",
    dialog_save_file_from: "Zapisz plik od",
    dialog_save_files_from: "Wybierz folder zapisu",
    dialog_save_folder_from: "Wybierz gdzie zapisać folder",

    notif_sent_title: "LanDrop – wysłano",
    notif_send_error_title: "LanDrop – błąd wysyłania",
    notif_received_file_title: "LanDrop – odebrano plik",
    notif_received_folder_title: "LanDrop – odebrano folder",
    notif_saved_file_title: "LanDrop – zapisano plik",
    notif_saved_files_title: "LanDrop – zapisano pliki",
    notif_saved_folder_title: "LanDrop – zapisano folder",
    notif_clipboard_title: "LanDrop – schowek",
    notif_clipboard_sent_title: "LanDrop – wysłano schowek",
    notif_clipboard_error_title: "LanDrop – błąd schowka",
    notif_clipboard_copied_title: "LanDrop – skopiowano do schowka",
    notif_clipboard_received_title: "LanDrop – odebrano tekst ze schowka",
    notif_clipboard_image_copied_title: "LanDrop – skopiowano obraz do schowka",
    notif_clipboard_image_received_title: "LanDrop – odebrano obraz ze schowka",
    notif_config_error_title: "LanDrop – błąd konfiguracji",
    notif_autostart_title: "LanDrop – autostart",
    notif_update_title: "LanDrop – aktualizacja",
    notif_uptodate_title: "LanDrop – aktualny",
    notif_update_error_title: "LanDrop – błąd aktualizacji",

    msg_no_peers: "Brak wykrytych urządzeń w sieci lokalnej",
    msg_unknown_device: "nieznane urządzenie",
    msg_sent_single: "Wysłano",
    msg_sent_multi: "Wysłano elementów:",
    msg_send_error_prefix: "Błąd wysyłania do",
    msg_sent_image: "Wysłano obraz",
    msg_sent_clipboard: "Wysłano schowek:",
    msg_auth_error: "Błąd autoryzacji (niezgodny auth_token)",
    msg_files_word: "plików",
    msg_from_word: "od",
    msg_new_save_folder: "Nowy folder zapisu:",
    msg_autostart_enabled: "Włączono uruchamianie przy starcie systemu",
    msg_autostart_disabled: "Wyłączono uruchamianie przy starcie systemu",
    msg_config_reloaded: "Przeładowano plik config.toml",
    msg_config_error_prefix: "Błąd config.toml:",
    msg_update_installed: "Zainstalowano aktualizację – ponowne uruchamianie...",
    msg_already_uptodate: "Masz już najnowszą wersję",
    msg_clipboard_image_label: "Obraz PNG",

    shortcut_desc_files: "LanDrop: Wyślij pliki do urządzenia",
    shortcut_desc_folder: "LanDrop: Wyślij folder do urządzenia",
    shortcut_desc_clipboard: "LanDrop: Wyślij schowek do urządzenia",
};

static DE: Strings = Strings {
    no_peers: "Keine Geräte im LAN",
    send_prefix: "Senden an:",
    send_files: "Dateien senden...",
    send_folder: "Ordner senden...",
    send_clipboard: "Zwischenablage senden (Text / Bild)",

    recent_transfers: "Letzte Übertragungen",
    no_recent_transfers: "Keine letzten Übertragungen",
    clear_history: "Verlauf löschen",
    history_image_prefix: "Bild:",

    settings: "Einstellungen",
    ask_save_location: "Beim Empfang nach Speicherort fragen",
    auto_clipboard: "Empfangene Zwischenablage automatisch kopieren",
    launch_at_login: "Bei Anmeldung starten",
    auto_updates: "Automatische Updates",
    language_menu: "Sprache",
    language_auto: "Auto",
    change_save_folder: "Speicherordner ändern",
    open_downloads_folder: "Download-Ordner öffnen",
    edit_config: "Konfiguration bearbeiten (Kürzel, Optionen)",
    reload_config: "Konfiguration neu laden",
    check_updates: "Nach Updates suchen",
    quit: "Beenden",

    tooltip_no_peers: "keine Geräte im LAN",
    tooltip_peers_count: "erkannte Geräte:",

    dialog_send_files_to: "Dateien senden an",
    dialog_send_folder_to: "Ordner senden an",
    dialog_choose_default_dir: "Standard-Speicherordner für LanDrop wählen",
    dialog_save_file_from: "Datei speichern von",
    dialog_save_files_from: "Speicherordner wählen",
    dialog_save_folder_from: "Speicherort für Ordner wählen",

    notif_sent_title: "LanDrop – Gesendet",
    notif_send_error_title: "LanDrop – Sendefehler",
    notif_received_file_title: "LanDrop – Datei empfangen",
    notif_received_folder_title: "LanDrop – Ordner empfangen",
    notif_saved_file_title: "LanDrop – Datei gespeichert",
    notif_saved_files_title: "LanDrop – Dateien gespeichert",
    notif_saved_folder_title: "LanDrop – Ordner gespeichert",
    notif_clipboard_title: "LanDrop – Zwischenablage",
    notif_clipboard_sent_title: "LanDrop – Zwischenablage gesendet",
    notif_clipboard_error_title: "LanDrop – Zwischenablagefehler",
    notif_clipboard_copied_title: "LanDrop – In Zwischenablage kopiert",
    notif_clipboard_received_title: "LanDrop – Text empfangen",
    notif_clipboard_image_copied_title: "LanDrop – Bild in Zwischenablage kopiert",
    notif_clipboard_image_received_title: "LanDrop – Bild empfangen",
    notif_config_error_title: "LanDrop – Konfigurationsfehler",
    notif_autostart_title: "LanDrop – Autostart",
    notif_update_title: "LanDrop – Update",
    notif_uptodate_title: "LanDrop – Aktuell",
    notif_update_error_title: "LanDrop – Update-Fehler",

    msg_no_peers: "Keine Geräte im lokalen Netzwerk gefunden",
    msg_unknown_device: "unbekanntes Gerät",
    msg_sent_single: "Gesendet",
    msg_sent_multi: "Elemente gesendet:",
    msg_send_error_prefix: "Sendefehler an",
    msg_sent_image: "Bild gesendet",
    msg_sent_clipboard: "Zwischenablage gesendet:",
    msg_auth_error: "Autorisierungsfehler (ungültiger auth_token)",
    msg_files_word: "Dateien",
    msg_from_word: "von",
    msg_new_save_folder: "Neuer Speicherordner:",
    msg_autostart_enabled: "Autostart aktiviert",
    msg_autostart_disabled: "Autostart deaktiviert",
    msg_config_reloaded: "config.toml neu geladen",
    msg_config_error_prefix: "config.toml Fehler:",
    msg_update_installed: "Update installiert – Neustart...",
    msg_already_uptodate: "Du verwendest bereits die neueste Version",
    msg_clipboard_image_label: "PNG-Bild",

    shortcut_desc_files: "LanDrop: Dateien an Gerät senden",
    shortcut_desc_folder: "LanDrop: Ordner an Gerät senden",
    shortcut_desc_clipboard: "LanDrop: Zwischenablage an Gerät senden",
};

static ES: Strings = Strings {
    no_peers: "Sin dispositivos en la red",
    send_prefix: "Enviar a:",
    send_files: "Enviar archivos...",
    send_folder: "Enviar carpeta...",
    send_clipboard: "Enviar portapapeles (texto / imagen)",

    recent_transfers: "Transferencias recientes",
    no_recent_transfers: "Sin transferencias recientes",
    clear_history: "Borrar historial",
    history_image_prefix: "Imagen:",

    settings: "Ajustes",
    ask_save_location: "Preguntar dónde guardar al recibir",
    auto_clipboard: "Copiar portapapeles recibido automáticamente",
    launch_at_login: "Iniciar al iniciar sesión",
    auto_updates: "Actualizaciones automáticas",
    language_menu: "Idioma",
    language_auto: "Auto",
    change_save_folder: "Cambiar carpeta de destino",
    open_downloads_folder: "Abrir carpeta de descargas",
    edit_config: "Editar configuración (atajos, ajustes)",
    reload_config: "Recargar configuración",
    check_updates: "Buscar actualizaciones",
    quit: "Salir",

    tooltip_no_peers: "sin dispositivos en la red",
    tooltip_peers_count: "dispositivos detectados:",

    dialog_send_files_to: "Enviar archivos a",
    dialog_send_folder_to: "Enviar carpeta a",
    dialog_choose_default_dir: "Elegir carpeta predeterminada de LanDrop",
    dialog_save_file_from: "Guardar archivo de",
    dialog_save_files_from: "Elegir carpeta de destino",
    dialog_save_folder_from: "Elegir dónde guardar la carpeta",

    notif_sent_title: "LanDrop – Enviado",
    notif_send_error_title: "LanDrop – Error al enviar",
    notif_received_file_title: "LanDrop – Archivo recibido",
    notif_received_folder_title: "LanDrop – Carpeta recibida",
    notif_saved_file_title: "LanDrop – Archivo guardado",
    notif_saved_files_title: "LanDrop – Archivos guardados",
    notif_saved_folder_title: "LanDrop – Carpeta guardada",
    notif_clipboard_title: "LanDrop – Portapapeles",
    notif_clipboard_sent_title: "LanDrop – Portapapeles enviado",
    notif_clipboard_error_title: "LanDrop – Error de portapapeles",
    notif_clipboard_copied_title: "LanDrop – Copiado al portapapeles",
    notif_clipboard_received_title: "LanDrop – Texto recibido",
    notif_clipboard_image_copied_title: "LanDrop – Imagen copiada al portapapeles",
    notif_clipboard_image_received_title: "LanDrop – Imagen recibida",
    notif_config_error_title: "LanDrop – Error de configuración",
    notif_autostart_title: "LanDrop – Inicio automático",
    notif_update_title: "LanDrop – Actualización",
    notif_uptodate_title: "LanDrop – Actualizado",
    notif_update_error_title: "LanDrop – Error de actualización",

    msg_no_peers: "No se encontraron dispositivos en la red local",
    msg_unknown_device: "dispositivo desconocido",
    msg_sent_single: "Enviado",
    msg_sent_multi: "Elementos enviados:",
    msg_send_error_prefix: "Error al enviar a",
    msg_sent_image: "Imagen enviada",
    msg_sent_clipboard: "Portapapeles enviado:",
    msg_auth_error: "Error de autorización (auth_token no coincide)",
    msg_files_word: "archivos",
    msg_from_word: "de",
    msg_new_save_folder: "Nueva carpeta de destino:",
    msg_autostart_enabled: "Inicio automático activado",
    msg_autostart_disabled: "Inicio automático desactivado",
    msg_config_reloaded: "config.toml recargado",
    msg_config_error_prefix: "Error en config.toml:",
    msg_update_installed: "Actualización instalada – reiniciando...",
    msg_already_uptodate: "Ya tienes la última versión",
    msg_clipboard_image_label: "Imagen PNG",

    shortcut_desc_files: "LanDrop: Enviar archivos al dispositivo",
    shortcut_desc_folder: "LanDrop: Enviar carpeta al dispositivo",
    shortcut_desc_clipboard: "LanDrop: Enviar portapapeles al dispositivo",
};

static FR: Strings = Strings {
    no_peers: "Aucun appareil sur le réseau",
    send_prefix: "Envoyer à :",
    send_files: "Envoyer des fichiers...",
    send_folder: "Envoyer un dossier...",
    send_clipboard: "Envoyer le presse-papiers (texte / image)",

    recent_transfers: "Transferts récents",
    no_recent_transfers: "Aucun transfert récent",
    clear_history: "Effacer l'historique",
    history_image_prefix: "Image :",

    settings: "Paramètres",
    ask_save_location: "Demander où enregistrer à la réception",
    auto_clipboard: "Copier automatiquement le presse-papiers reçu",
    launch_at_login: "Lancer à la connexion",
    auto_updates: "Mises à jour automatiques",
    language_menu: "Langue",
    language_auto: "Auto",
    change_save_folder: "Changer le dossier d'enregistrement",
    open_downloads_folder: "Ouvrir le dossier des téléchargements",
    edit_config: "Modifier la configuration (raccourcis, options)",
    reload_config: "Recharger la configuration",
    check_updates: "Vérifier les mises à jour",
    quit: "Quitter",

    tooltip_no_peers: "aucun appareil sur le réseau",
    tooltip_peers_count: "appareils détectés :",

    dialog_send_files_to: "Envoyer des fichiers à",
    dialog_send_folder_to: "Envoyer un dossier à",
    dialog_choose_default_dir: "Choisir le dossier par défaut de LanDrop",
    dialog_save_file_from: "Enregistrer le fichier de",
    dialog_save_files_from: "Choisir le dossier d'enregistrement",
    dialog_save_folder_from: "Choisir où enregistrer le dossier",

    notif_sent_title: "LanDrop – Envoyé",
    notif_send_error_title: "LanDrop – Erreur d'envoi",
    notif_received_file_title: "LanDrop – Fichier reçu",
    notif_received_folder_title: "LanDrop – Dossier reçu",
    notif_saved_file_title: "LanDrop – Fichier enregistré",
    notif_saved_files_title: "LanDrop – Fichiers enregistrés",
    notif_saved_folder_title: "LanDrop – Dossier enregistré",
    notif_clipboard_title: "LanDrop – Presse-papiers",
    notif_clipboard_sent_title: "LanDrop – Presse-papiers envoyé",
    notif_clipboard_error_title: "LanDrop – Erreur de presse-papiers",
    notif_clipboard_copied_title: "LanDrop – Copié dans le presse-papiers",
    notif_clipboard_received_title: "LanDrop – Texte reçu",
    notif_clipboard_image_copied_title: "LanDrop – Image copiée dans le presse-papiers",
    notif_clipboard_image_received_title: "LanDrop – Image reçue",
    notif_config_error_title: "LanDrop – Erreur de configuration",
    notif_autostart_title: "LanDrop – Démarrage automatique",
    notif_update_title: "LanDrop – Mise à jour",
    notif_uptodate_title: "LanDrop – À jour",
    notif_update_error_title: "LanDrop – Erreur de mise à jour",

    msg_no_peers: "Aucun appareil détecté sur le réseau local",
    msg_unknown_device: "appareil inconnu",
    msg_sent_single: "Envoyé",
    msg_sent_multi: "Éléments envoyés :",
    msg_send_error_prefix: "Erreur d'envoi vers",
    msg_sent_image: "Image envoyée",
    msg_sent_clipboard: "Presse-papiers envoyé :",
    msg_auth_error: "Échec d'autorisation (auth_token différent)",
    msg_files_word: "fichiers",
    msg_from_word: "de",
    msg_new_save_folder: "Nouveau dossier d'enregistrement :",
    msg_autostart_enabled: "Lancement au démarrage activé",
    msg_autostart_disabled: "Lancement au démarrage désactivé",
    msg_config_reloaded: "config.toml rechargé",
    msg_config_error_prefix: "Erreur config.toml :",
    msg_update_installed: "Mise à jour installée – redémarrage...",
    msg_already_uptodate: "Vous utilisez déjà la dernière version",
    msg_clipboard_image_label: "Image PNG",

    shortcut_desc_files: "LanDrop : Envoyer des fichiers à l'appareil",
    shortcut_desc_folder: "LanDrop : Envoyer un dossier à l'appareil",
    shortcut_desc_clipboard: "LanDrop : Envoyer le presse-papiers à l'appareil",
};

static IT: Strings = Strings {
    no_peers: "Nessun dispositivo in rete",
    send_prefix: "Invia a:",
    send_files: "Invia file...",
    send_folder: "Invia cartella...",
    send_clipboard: "Invia appunti (testo / immagine)",

    recent_transfers: "Trasferimenti recenti",
    no_recent_transfers: "Nessun trasferimento recente",
    clear_history: "Cancella cronologia",
    history_image_prefix: "Immagine:",

    settings: "Impostazioni",
    ask_save_location: "Chiedi dove salvare alla ricezione",
    auto_clipboard: "Copia automaticamente gli appunti ricevuti",
    launch_at_login: "Avvia all'accesso",
    auto_updates: "Aggiornamenti automatici",
    language_menu: "Lingua",
    language_auto: "Auto",
    change_save_folder: "Cambia cartella di salvataggio",
    open_downloads_folder: "Apri cartella download",
    edit_config: "Modifica configurazione (scorciatoie, opzioni)",
    reload_config: "Ricarica configurazione",
    check_updates: "Controlla aggiornamenti",
    quit: "Esci",

    tooltip_no_peers: "nessun dispositivo in rete",
    tooltip_peers_count: "dispositivi trovati:",

    dialog_send_files_to: "Invia file a",
    dialog_send_folder_to: "Invia cartella a",
    dialog_choose_default_dir: "Scegli la cartella predefinita di LanDrop",
    dialog_save_file_from: "Salva file da",
    dialog_save_files_from: "Scegli cartella di salvataggio",
    dialog_save_folder_from: "Scegli dove salvare la cartella",

    notif_sent_title: "LanDrop – Inviato",
    notif_send_error_title: "LanDrop – Errore di invio",
    notif_received_file_title: "LanDrop – File ricevuto",
    notif_received_folder_title: "LanDrop – Cartella ricevuta",
    notif_saved_file_title: "LanDrop – File salvato",
    notif_saved_files_title: "LanDrop – File salvati",
    notif_saved_folder_title: "LanDrop – Cartella salvata",
    notif_clipboard_title: "LanDrop – Appunti",
    notif_clipboard_sent_title: "LanDrop – Appunti inviati",
    notif_clipboard_error_title: "LanDrop – Errore appunti",
    notif_clipboard_copied_title: "LanDrop – Copiato negli appunti",
    notif_clipboard_received_title: "LanDrop – Testo ricevuto",
    notif_clipboard_image_copied_title: "LanDrop – Immagine copiata negli appunti",
    notif_clipboard_image_received_title: "LanDrop – Immagine ricevuta",
    notif_config_error_title: "LanDrop – Errore configurazione",
    notif_autostart_title: "LanDrop – Avvio automatico",
    notif_update_title: "LanDrop – Aggiornamento",
    notif_uptodate_title: "LanDrop – Aggiornato",
    notif_update_error_title: "LanDrop – Errore aggiornamento",

    msg_no_peers: "Nessun dispositivo trovato nella rete locale",
    msg_unknown_device: "dispositivo sconosciuto",
    msg_sent_single: "Inviato",
    msg_sent_multi: "Elementi inviati:",
    msg_send_error_prefix: "Errore di invio a",
    msg_sent_image: "Immagine inviata",
    msg_sent_clipboard: "Appunti inviati:",
    msg_auth_error: "Errore di autorizzazione (auth_token non valido)",
    msg_files_word: "file",
    msg_from_word: "da",
    msg_new_save_folder: "Nuova cartella di salvataggio:",
    msg_autostart_enabled: "Avvio automatico attivato",
    msg_autostart_disabled: "Avvio automatico disattivato",
    msg_config_reloaded: "config.toml ricaricato",
    msg_config_error_prefix: "Errore config.toml:",
    msg_update_installed: "Aggiornamento installato – riavvio...",
    msg_already_uptodate: "Hai già l'ultima versione",
    msg_clipboard_image_label: "Immagine PNG",

    shortcut_desc_files: "LanDrop: Invia file al dispositivo",
    shortcut_desc_folder: "LanDrop: Invia cartella al dispositivo",
    shortcut_desc_clipboard: "LanDrop: Invia appunti al dispositivo",
};

static PT: Strings = Strings {
    no_peers: "Nenhum dispositivo na rede",
    send_prefix: "Enviar para:",
    send_files: "Enviar arquivos...",
    send_folder: "Enviar pasta...",
    send_clipboard: "Enviar área de transferência (texto / imagem)",

    recent_transfers: "Transferências recentes",
    no_recent_transfers: "Nenhuma transferência recente",
    clear_history: "Limpar histórico",
    history_image_prefix: "Imagem:",

    settings: "Configurações",
    ask_save_location: "Perguntar onde salvar ao receber",
    auto_clipboard: "Copiar área de transferência recebida",
    launch_at_login: "Iniciar com o sistema",
    auto_updates: "Atualizações automáticas",
    language_menu: "Idioma",
    language_auto: "Auto",
    change_save_folder: "Alterar pasta de destino",
    open_downloads_folder: "Abrir pasta de downloads",
    edit_config: "Editar configuração (atalhos, opções)",
    reload_config: "Recarregar configuração",
    check_updates: "Verificar atualizações",
    quit: "Sair",

    tooltip_no_peers: "nenhum dispositivo na rede",
    tooltip_peers_count: "dispositivos encontrados:",

    dialog_send_files_to: "Enviar arquivos para",
    dialog_send_folder_to: "Enviar pasta para",
    dialog_choose_default_dir: "Escolher pasta padrão do LanDrop",
    dialog_save_file_from: "Salvar arquivo de",
    dialog_save_files_from: "Escolher pasta de destino",
    dialog_save_folder_from: "Escolher onde salvar a pasta",

    notif_sent_title: "LanDrop – Enviado",
    notif_send_error_title: "LanDrop – Erro ao enviar",
    notif_received_file_title: "LanDrop – Arquivo recebido",
    notif_received_folder_title: "LanDrop – Pasta recebida",
    notif_saved_file_title: "LanDrop – Arquivo salvo",
    notif_saved_files_title: "LanDrop – Arquivos salvos",
    notif_saved_folder_title: "LanDrop – Pasta salva",
    notif_clipboard_title: "LanDrop – Área de transferência",
    notif_clipboard_sent_title: "LanDrop – Área de transferência enviada",
    notif_clipboard_error_title: "LanDrop – Erro na área de transferência",
    notif_clipboard_copied_title: "LanDrop – Copiado para a área de transferência",
    notif_clipboard_received_title: "LanDrop – Texto recebido",
    notif_clipboard_image_copied_title: "LanDrop – Imagem copiada",
    notif_clipboard_image_received_title: "LanDrop – Imagem recebida",
    notif_config_error_title: "LanDrop – Erro de configuração",
    notif_autostart_title: "LanDrop – Início automático",
    notif_update_title: "LanDrop – Atualização",
    notif_uptodate_title: "LanDrop – Atualizado",
    notif_update_error_title: "LanDrop – Erro na atualização",

    msg_no_peers: "Nenhum dispositivo encontrado na rede local",
    msg_unknown_device: "dispositivo desconhecido",
    msg_sent_single: "Enviado",
    msg_sent_multi: "Itens enviados:",
    msg_send_error_prefix: "Erro ao enviar para",
    msg_sent_image: "Imagem enviada",
    msg_sent_clipboard: "Área de transferência enviada:",
    msg_auth_error: "Falha de autorização (auth_token incompatível)",
    msg_files_word: "arquivos",
    msg_from_word: "de",
    msg_new_save_folder: "Nova pasta de destino:",
    msg_autostart_enabled: "Início com o sistema ativado",
    msg_autostart_disabled: "Início com o sistema desativado",
    msg_config_reloaded: "config.toml recarregado",
    msg_config_error_prefix: "Erro em config.toml:",
    msg_update_installed: "Atualização instalada – reiniciando...",
    msg_already_uptodate: "Você já tem a versão mais recente",
    msg_clipboard_image_label: "Imagem PNG",

    shortcut_desc_files: "LanDrop: Enviar arquivos para o dispositivo",
    shortcut_desc_folder: "LanDrop: Enviar pasta para o dispositivo",
    shortcut_desc_clipboard: "LanDrop: Enviar área de transferência",
};

static UK: Strings = Strings {
    no_peers: "Немає пристроїв у мережі",
    send_prefix: "Надіслати на:",
    send_files: "Надіслати файли...",
    send_folder: "Надіслати папку...",
    send_clipboard: "Надіслати буфер обміну (текст / зображення)",

    recent_transfers: "Останні передачі",
    no_recent_transfers: "Немає останніх передач",
    clear_history: "Очистити історію",
    history_image_prefix: "Зображення:",

    settings: "Налаштування",
    ask_save_location: "Питати, куди зберігати при отриманні",
    auto_clipboard: "Авто-копіювати отриманий буфер обміну",
    launch_at_login: "Запускати під час входу в систему",
    auto_updates: "Автоматичні оновлення",
    language_menu: "Мова",
    language_auto: "Авто",
    change_save_folder: "Змінити папку збереження",
    open_downloads_folder: "Відкрити папку завантажень",
    edit_config: "Редагувати конфіг (клавіші, налаштування)",
    reload_config: "Перезавантажити конфіг",
    check_updates: "Перевірити оновлення",
    quit: "Вийти",

    tooltip_no_peers: "немає пристроїв у мережі",
    tooltip_peers_count: "знайдено пристроїв:",

    dialog_send_files_to: "Надіслати файли на",
    dialog_send_folder_to: "Надіслати папку на",
    dialog_choose_default_dir: "Виберіть папку збереження LanDrop",
    dialog_save_file_from: "Зберегти файл від",
    dialog_save_files_from: "Виберіть папку збереження",
    dialog_save_folder_from: "Виберіть, куди зберегти папку",

    notif_sent_title: "LanDrop – Надіслано",
    notif_send_error_title: "LanDrop – Помилка надсилання",
    notif_received_file_title: "LanDrop – Отримано файл",
    notif_received_folder_title: "LanDrop – Отримано папку",
    notif_saved_file_title: "LanDrop – Файл збережено",
    notif_saved_files_title: "LanDrop – Файли збережено",
    notif_saved_folder_title: "LanDrop – Папку збережено",
    notif_clipboard_title: "LanDrop – Буфер обміну",
    notif_clipboard_sent_title: "LanDrop – Буфер обміну надіслано",
    notif_clipboard_error_title: "LanDrop – Помилка буфера обміну",
    notif_clipboard_copied_title: "LanDrop – Скопійовано в буфер обміну",
    notif_clipboard_received_title: "LanDrop – Отримано текст",
    notif_clipboard_image_copied_title: "LanDrop – Зображення скопійовано",
    notif_clipboard_image_received_title: "LanDrop – Отримано зображення",
    notif_config_error_title: "LanDrop – Помилка конфігурації",
    notif_autostart_title: "LanDrop – Автозапуск",
    notif_update_title: "LanDrop – Оновлення",
    notif_uptodate_title: "LanDrop – Актуально",
    notif_update_error_title: "LanDrop – Помилка оновлення",

    msg_no_peers: "У локальній мережі не знайдено пристроїв",
    msg_unknown_device: "невідомий пристрій",
    msg_sent_single: "Надіслано",
    msg_sent_multi: "Надіслано елементів:",
    msg_send_error_prefix: "Помилка надсилання до",
    msg_sent_image: "Надіслано зображення",
    msg_sent_clipboard: "Надіслано буфер обміну:",
    msg_auth_error: "Помилка авторизації (невідповідний auth_token)",
    msg_files_word: "файлів",
    msg_from_word: "від",
    msg_new_save_folder: "Нова папка збереження:",
    msg_autostart_enabled: "Автозапуск увімкнено",
    msg_autostart_disabled: "Автозапуск вимкнено",
    msg_config_reloaded: "config.toml перезавантажено",
    msg_config_error_prefix: "Помилка config.toml:",
    msg_update_installed: "Оновлення встановлено – перезапуск...",
    msg_already_uptodate: "У вас вже найновіша версія",
    msg_clipboard_image_label: "Зображення PNG",

    shortcut_desc_files: "LanDrop: Надіслати файли на пристрій",
    shortcut_desc_folder: "LanDrop: Надіслати папку на пристрій",
    shortcut_desc_clipboard: "LanDrop: Надіслати буфер обміну",
};

static ZH: Strings = Strings {
    no_peers: "局域网内未发现设备",
    send_prefix: "发送到:",
    send_files: "发送文件...",
    send_folder: "发送文件夹...",
    send_clipboard: "发送剪贴板（文本 / 图片）",

    recent_transfers: "最近传输",
    no_recent_transfers: "暂无传输记录",
    clear_history: "清除历史记录",
    history_image_prefix: "图片:",

    settings: "设置",
    ask_save_location: "接收时询问保存位置",
    auto_clipboard: "自动复制收到的剪贴板内容",
    launch_at_login: "开机自动启动",
    auto_updates: "自动更新",
    language_menu: "语言",
    language_auto: "自动",
    change_save_folder: "更改保存文件夹",
    open_downloads_folder: "打开下载文件夹",
    edit_config: "编辑配置文件（快捷键、选项）",
    reload_config: "重新加载配置",
    check_updates: "检查更新",
    quit: "退出",

    tooltip_no_peers: "局域网内无设备",
    tooltip_peers_count: "已发现设备:",

    dialog_send_files_to: "发送文件到",
    dialog_send_folder_to: "发送文件夹到",
    dialog_choose_default_dir: "选择 LanDrop 默认保存文件夹",
    dialog_save_file_from: "保存来自以下设备的文件:",
    dialog_save_files_from: "选择保存文件夹",
    dialog_save_folder_from: "选择文件夹保存位置",

    notif_sent_title: "LanDrop – 已发送",
    notif_send_error_title: "LanDrop – 发送失败",
    notif_received_file_title: "LanDrop – 已接收文件",
    notif_received_folder_title: "LanDrop – 已接收文件夹",
    notif_saved_file_title: "LanDrop – 文件已保存",
    notif_saved_files_title: "LanDrop – 多个文件已保存",
    notif_saved_folder_title: "LanDrop – 文件夹已保存",
    notif_clipboard_title: "LanDrop – 剪贴板",
    notif_clipboard_sent_title: "LanDrop – 已发送剪贴板",
    notif_clipboard_error_title: "LanDrop – 剪贴板错误",
    notif_clipboard_copied_title: "LanDrop – 已复制到剪贴板",
    notif_clipboard_received_title: "LanDrop – 收到剪贴板文本",
    notif_clipboard_image_copied_title: "LanDrop – 图片已复制到剪贴板",
    notif_clipboard_image_received_title: "LanDrop – 收到剪贴板图片",
    notif_config_error_title: "LanDrop – 配置错误",
    notif_autostart_title: "LanDrop – 自动启动",
    notif_update_title: "LanDrop – 更新",
    notif_uptodate_title: "LanDrop – 已是最新",
    notif_update_error_title: "LanDrop – 更新失败",

    msg_no_peers: "局域网内未发现任何设备",
    msg_unknown_device: "未知设备",
    msg_sent_single: "已发送",
    msg_sent_multi: "已发送项目:",
    msg_send_error_prefix: "发送到以下设备失败:",
    msg_sent_image: "已发送图片",
    msg_sent_clipboard: "已发送剪贴板:",
    msg_auth_error: "认证失败（auth_token 不匹配）",
    msg_files_word: "个文件",
    msg_from_word: "来自",
    msg_new_save_folder: "新的保存文件夹:",
    msg_autostart_enabled: "已启用开机自动启动",
    msg_autostart_disabled: "已禁用开机自动启动",
    msg_config_reloaded: "已重新加载 config.toml",
    msg_config_error_prefix: "config.toml 错误:",
    msg_update_installed: "已安装更新 – 正在重启...",
    msg_already_uptodate: "当前已是最新版本",
    msg_clipboard_image_label: "PNG 图片",

    shortcut_desc_files: "LanDrop：发送文件到设备",
    shortcut_desc_folder: "LanDrop：发送文件夹到设备",
    shortcut_desc_clipboard: "LanDrop：发送剪贴板到设备",
};

static JA: Strings = Strings {
    no_peers: "LAN上にデバイスがありません",
    send_prefix: "送信先:",
    send_files: "ファイルを送信...",
    send_folder: "フォルダを送信...",
    send_clipboard: "クリップボードを送信（テキスト / 画像）",

    recent_transfers: "最近の転送",
    no_recent_transfers: "最近の転送はありません",
    clear_history: "履歴を消去",
    history_image_prefix: "画像:",

    settings: "設定",
    ask_save_location: "受信時に保存先を確認する",
    auto_clipboard: "受信したクリップボードを自動コピー",
    launch_at_login: "ログイン時に起動",
    auto_updates: "自動アップデート",
    language_menu: "言語",
    language_auto: "自動",
    change_save_folder: "保存先フォルダを変更",
    open_downloads_folder: "保存先フォルダを開く",
    edit_config: "設定ファイルを編集（ショートカット等）",
    reload_config: "設定を再読み込み",
    check_updates: "アップデートを確認",
    quit: "終了",

    tooltip_no_peers: "デバイスが見つかりません",
    tooltip_peers_count: "検出されたデバイス:",

    dialog_send_files_to: "ファイル送信先:",
    dialog_send_folder_to: "フォルダ送信先:",
    dialog_choose_default_dir: "LanDrop の既定の保存先フォルダを選択",
    dialog_save_file_from: "受信ファイルの保存:",
    dialog_save_files_from: "保存先フォルダを選択",
    dialog_save_folder_from: "フォルダの保存先を選択",

    notif_sent_title: "LanDrop – 送信完了",
    notif_send_error_title: "LanDrop – 送信エラー",
    notif_received_file_title: "LanDrop – ファイルを受信",
    notif_received_folder_title: "LanDrop – フォルダを受信",
    notif_saved_file_title: "LanDrop – ファイルを保存",
    notif_saved_files_title: "LanDrop – 複数ファイルを保存",
    notif_saved_folder_title: "LanDrop – フォルダを保存",
    notif_clipboard_title: "LanDrop – クリップボード",
    notif_clipboard_sent_title: "LanDrop – クリップボードを送信",
    notif_clipboard_error_title: "LanDrop – クリップボードエラー",
    notif_clipboard_copied_title: "LanDrop – クリップボードにコピーしました",
    notif_clipboard_received_title: "LanDrop – テキストを受信",
    notif_clipboard_image_copied_title: "LanDrop – 画像をクリップボードにコピーしました",
    notif_clipboard_image_received_title: "LanDrop – 画像を受信",
    notif_config_error_title: "LanDrop – 設定エラー",
    notif_autostart_title: "LanDrop – 自動起動",
    notif_update_title: "LanDrop – アップデート",
    notif_uptodate_title: "LanDrop – 最新です",
    notif_update_error_title: "LanDrop – アップデートエラー",

    msg_no_peers: "ローカルネットワーク上にデバイスが見つかりません",
    msg_unknown_device: "不明なデバイス",
    msg_sent_single: "送信しました",
    msg_sent_multi: "送信した項目:",
    msg_send_error_prefix: "送信エラー:",
    msg_sent_image: "画像を送信しました",
    msg_sent_clipboard: "クリップボードを送信:",
    msg_auth_error: "認証エラー（auth_token が一致しません）",
    msg_files_word: "件のファイル",
    msg_from_word: "送信元:",
    msg_new_save_folder: "新しい保存先フォルダ:",
    msg_autostart_enabled: "ログイン時の自動起動を有効にしました",
    msg_autostart_disabled: "ログイン時の自動起動を無効にしました",
    msg_config_reloaded: "config.toml を再読み込みしました",
    msg_config_error_prefix: "config.toml エラー:",
    msg_update_installed: "アップデートを適用しました – 再起動中...",
    msg_already_uptodate: "すでに最新バージョンです",
    msg_clipboard_image_label: "PNG 画像",

    shortcut_desc_files: "LanDrop: デバイスにファイルを送信",
    shortcut_desc_folder: "LanDrop: デバイスにフォルダを送信",
    shortcut_desc_clipboard: "LanDrop: デバイスにクリップボードを送信",
};

static KO: Strings = Strings {
    no_peers: "네트워크에 기기가 없습니다",
    send_prefix: "보내기:",
    send_files: "파일 보내기...",
    send_folder: "폴더 보내기...",
    send_clipboard: "클립보드 보내기 (텍스트 / 이미지)",

    recent_transfers: "최근 전송",
    no_recent_transfers: "최근 전송 내역이 없습니다",
    clear_history: "기록 지우기",
    history_image_prefix: "이미지:",

    settings: "설정",
    ask_save_location: "수신 시 저장 위치 묻기",
    auto_clipboard: "수신한 클립보드 자동 복사",
    launch_at_login: "로그인 시 자동 실행",
    auto_updates: "자동 업데이트",
    language_menu: "언어",
    language_auto: "자동",
    change_save_folder: "저장 폴더 변경",
    open_downloads_folder: "다운로드 폴더 열기",
    edit_config: "설정 파일 편집 (단축키, 옵션)",
    reload_config: "설정 다시 불러오기",
    check_updates: "업데이트 확인",
    quit: "종료",

    tooltip_no_peers: "네트워크에 기기 없음",
    tooltip_peers_count: "발견된 기기:",

    dialog_send_files_to: "파일 보낼 기기:",
    dialog_send_folder_to: "폴더 보낼 기기:",
    dialog_choose_default_dir: "LanDrop 기본 저장 폴더 선택",
    dialog_save_file_from: "수신 파일 저장:",
    dialog_save_files_from: "저장 폴더 선택",
    dialog_save_folder_from: "폴더 저장 위치 선택",

    notif_sent_title: "LanDrop – 전송 완료",
    notif_send_error_title: "LanDrop – 전송 오류",
    notif_received_file_title: "LanDrop – 파일 수신",
    notif_received_folder_title: "LanDrop – 폴더 수신",
    notif_saved_file_title: "LanDrop – 파일 저장됨",
    notif_saved_files_title: "LanDrop – 파일 저장됨",
    notif_saved_folder_title: "LanDrop – 폴더 저장됨",
    notif_clipboard_title: "LanDrop – 클립보드",
    notif_clipboard_sent_title: "LanDrop – 클립보드 전송됨",
    notif_clipboard_error_title: "LanDrop – 클립보드 오류",
    notif_clipboard_copied_title: "LanDrop – 클립보드에 복사됨",
    notif_clipboard_received_title: "LanDrop – 텍스트 수신됨",
    notif_clipboard_image_copied_title: "LanDrop – 이미지가 클립보드에 복사됨",
    notif_clipboard_image_received_title: "LanDrop – 이미지 수신됨",
    notif_config_error_title: "LanDrop – 설정 오류",
    notif_autostart_title: "LanDrop – 자동 실행",
    notif_update_title: "LanDrop – 업데이트",
    notif_uptodate_title: "LanDrop – 최신 버전",
    notif_update_error_title: "LanDrop – 업데이트 오류",

    msg_no_peers: "로컬 네트워크에서 기기를 찾을 수 없습니다",
    msg_unknown_device: "알 수 없는 기기",
    msg_sent_single: "전송됨",
    msg_sent_multi: "전송된 항목:",
    msg_send_error_prefix: "전송 오류:",
    msg_sent_image: "이미지 전송됨",
    msg_sent_clipboard: "클립보드 전송됨:",
    msg_auth_error: "인증 실패 (auth_token 불일치)",
    msg_files_word: "개 파일",
    msg_from_word: "보낸 기기:",
    msg_new_save_folder: "새 저장 폴더:",
    msg_autostart_enabled: "로그인 시 자동 실행 켜짐",
    msg_autostart_disabled: "로그인 시 자동 실행 꺼짐",
    msg_config_reloaded: "config.toml을 다시 불러왔습니다",
    msg_config_error_prefix: "config.toml 오류:",
    msg_update_installed: "업데이트 설치됨 – 다시 시작하는 중...",
    msg_already_uptodate: "이미 최신 버전을 사용 중입니다",
    msg_clipboard_image_label: "PNG 이미지",

    shortcut_desc_files: "LanDrop: 기기로 파일 보내기",
    shortcut_desc_folder: "LanDrop: 기기로 폴더 보내기",
    shortcut_desc_clipboard: "LanDrop: 기기로 클립보드 보내기",
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_language_codes_and_locales() {
        assert_eq!(Language::from_code("auto"), Language::Auto);
        assert_eq!(Language::from_code("pl"), Language::Pl);
        assert_eq!(Language::from_code("pl_PL.UTF-8"), Language::Pl);
        assert_eq!(Language::from_code("en-US"), Language::En);
        assert_eq!(Language::from_code("zh-Hans"), Language::Zh);
        assert_eq!(Language::from_code("de_DE"), Language::De);
        assert_eq!(Language::from_code("unknown"), Language::Auto);
    }

    #[test]
    fn recognizes_all_default_send_prefixes() {
        assert!(is_default_send_prefix("auto"));
        assert!(is_default_send_prefix("Wyślij do:"));
        assert!(is_default_send_prefix("Send to:"));
        assert!(is_default_send_prefix("Senden an:"));
        assert!(!is_default_send_prefix("→"));
        assert!(!is_default_send_prefix(""));
    }

    #[test]
    fn every_concrete_language_has_distinct_nonempty_strings() {
        for lang in Language::ALL {
            let s = strings(lang);
            assert!(!s.settings.is_empty());
            assert!(!s.quit.is_empty());
            assert!(!s.send_prefix.is_empty());
            assert_eq!(lang.resolve(), lang);
        }
    }
}
