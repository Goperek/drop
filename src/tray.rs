use crate::autostart;
use crate::client::{self, TransferContext, format_bytes, send_notification};
use crate::config::{Config, collapse_tilde};
use crate::discovery::{DiscoveryHandle, Peer, PeerMap, sorted_peers};
use crate::history::{HistoryEntry, TransferHistory, activate_history_entry};
use crate::i18n::{self, Language};
use crate::shortcuts::{GlobalShortcutController, ShortcutAction, display_shortcut};
use crate::updater;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use tokio::sync::{broadcast, watch};
use tracing::{error, info, warn};

/// Uruchamia główną pętlę zasobnika systemowego / paska menu (ultra minimalistyczne menu).
pub fn run_tray(
    rt_handle: tokio::runtime::Handle,
    transfer_ctx: TransferContext,
    peers: PeerMap,
    discovery: Arc<DiscoveryHandle>,
    port_tx: watch::Sender<u16>,
    restart_flag: Arc<AtomicBool>,
    shutdown_tx: watch::Sender<bool>,
) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        macos::run(
            rt_handle,
            transfer_ctx,
            peers,
            discovery,
            port_tx,
            restart_flag,
            shutdown_tx,
        )
    }

    #[cfg(target_os = "linux")]
    {
        linux::run(
            rt_handle,
            transfer_ctx,
            peers,
            discovery,
            port_tx,
            restart_flag,
            shutdown_tx,
        )
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (transfer_ctx, peers, discovery, port_tx, restart_flag);
        let mut shutdown_rx = shutdown_tx.subscribe();
        rt_handle.block_on(async move {
            let _ = shutdown_rx.wait_for(|v| *v).await;
        });
        Ok(())
    }
}

pub fn format_peer_label(peer: &Peer, cfg: &Config) -> String {
    let raw_prefix = cfg.menu.send_prefix.trim();
    let prefix = if raw_prefix.eq_ignore_ascii_case("auto") {
        cfg.tr().send_prefix
    } else {
        raw_prefix
    };
    if cfg.menu.show_ip {
        if prefix.is_empty() {
            format!("{} ({})", peer.name, peer.ip)
        } else {
            format!("{prefix} {} ({})", peer.name, peer.ip)
        }
    } else if prefix.is_empty() {
        peer.name.clone()
    } else {
        format!("{prefix} {}", peer.name)
    }
}

fn with_shortcut_hint(base: &str, cfg: &Config, spec: &str) -> String {
    if cfg.shortcuts.enabled {
        let hint = display_shortcut(spec);
        if !hint.is_empty() {
            return format!("{base}  ({hint})");
        }
    }
    base.to_string()
}

/// Wybiera domyślne urządzenie docelowe: ostatnio używane z historii -> pierwsze z listy.
pub fn pick_default_peer(peers: &PeerMap, history: &TransferHistory) -> Option<Peer> {
    let list = sorted_peers(peers);
    if list.is_empty() {
        return None;
    }
    if let Some(last_name) = history.last_peer_name()
        && let Some(p) = list.iter().find(|p| p.name == last_name)
    {
        return Some(p.clone());
    }
    list.into_iter().next()
}

pub fn dispatch_shortcut_action(
    action: ShortcutAction,
    rt_handle: &tokio::runtime::Handle,
    peers: &PeerMap,
    transfer_ctx: &TransferContext,
) {
    let Some(peer) = pick_default_peer(peers, &transfer_ctx.history) else {
        let cfg = transfer_ctx.config_snapshot();
        if cfg.device.notifications {
            let msg = cfg.tr().msg_no_peers;
            std::thread::spawn(move || {
                send_notification("LanDrop", msg);
            });
        }
        return;
    };

    let ctx = transfer_ctx.clone();
    match action {
        ShortcutAction::SendFiles => {
            rt_handle.spawn(async move {
                client::pick_and_send_files(peer, ctx).await;
            });
        }
        ShortcutAction::SendFolder => {
            rt_handle.spawn(async move {
                client::pick_and_send_folder(peer, ctx).await;
            });
        }
        ShortcutAction::SendClipboard => {
            rt_handle.spawn(async move {
                client::send_clipboard(peer, ctx).await;
            });
        }
    }
}

pub fn open_download_folder(cfg: &Config) {
    let dir = match cfg.ensure_download_dir() {
        Ok(d) => d,
        Err(e) => {
            error!("Nie udało się utworzyć katalogu pobranych: {e}");
            return;
        }
    };
    open_path_with_os(&dir);
}

pub fn open_config_file() {
    let path = Config::config_path();
    if !path.exists()
        && let Err(e) = Config::load_or_create()
    {
        error!("Nie udało się utworzyć pliku config.toml: {e}");
        return;
    }
    open_path_with_os(&path);
}

fn open_path_with_os(path: &Path) {
    #[cfg(target_os = "macos")]
    let cmd = "open";
    #[cfg(not(target_os = "macos"))]
    let cmd = "xdg-open";

    info!("Otwieranie: {}", path.display());
    if let Err(e) = Command::new(cmd).arg(path).spawn() {
        error!("Nie udało się uruchomić '{cmd}' dla {}: {e}", path.display());
    }
}

/// Otwiera natywny wybór folderu zapisu, aktualizuje config i zapisuje go w `config.toml`.
pub async fn change_download_dir(config: Arc<RwLock<Config>>, ui_tx: broadcast::Sender<()>) {
    let (current_dir, dialog_title) = config
        .read()
        .map(|g| (g.resolved_download_dir(), g.tr().dialog_choose_default_dir))
        .unwrap_or_else(|_| (std::path::PathBuf::new(), i18n::strings(Language::En).dialog_choose_default_dir));

    let mut dialog = rfd::AsyncFileDialog::new().set_title(dialog_title);
    if current_dir.exists() {
        dialog = dialog.set_directory(&current_dir);
    }

    let Some(folder) = dialog.pick_folder().await else {
        return;
    };

    let new_dir_str = collapse_tilde(folder.path());
    let (saved_ok, notifications, tr) = {
        let mut guard = match config.write() {
            Ok(g) => g,
            Err(_) => return,
        };
        guard.device.download_dir = new_dir_str.clone();
        (guard.save(), guard.device.notifications, guard.tr())
    };

    match saved_ok {
        Ok(()) => {
            info!("Zmieniono folder zapisu na: {new_dir_str}");
            if notifications {
                let body = format!("{} {new_dir_str}", tr.msg_new_save_folder);
                tokio::task::spawn_blocking(move || send_notification("LanDrop", &body));
            }
        }
        Err(e) => error!("Nie udało się zapisać nowego folderu w config.toml: {e}"),
    }

    let _ = ui_tx.send(());
}

pub fn toggle_ask_save_location(config: &Arc<RwLock<Config>>, ui_tx: &broadcast::Sender<()>) {
    let result = {
        let mut guard = match config.write() {
            Ok(g) => g,
            Err(_) => return,
        };
        guard.device.ask_save_location = !guard.device.ask_save_location;
        (guard.device.ask_save_location, guard.save())
    };

    match result {
        (enabled, Ok(())) => {
            info!(
                "Tryb wyboru miejsca zapisu przy odbiorze: {}",
                if enabled { "pytaj zawsze" } else { "automatyczny" }
            );
        }
        (_, Err(e)) => error!("Nie udało się zapisać ask_save_location w config.toml: {e}"),
    }

    let _ = ui_tx.send(());
}

pub fn toggle_auto_clipboard(config: &Arc<RwLock<Config>>, ui_tx: &broadcast::Sender<()>) {
    let result = {
        let mut guard = match config.write() {
            Ok(g) => g,
            Err(_) => return,
        };
        guard.device.auto_clipboard = !guard.device.auto_clipboard;
        (guard.device.auto_clipboard, guard.save())
    };

    match result {
        (enabled, Ok(())) => {
            info!(
                "Automatyczne kopiowanie odebranego schowka: {}",
                if enabled { "włączone" } else { "wyłączone" }
            );
        }
        (_, Err(e)) => error!("Nie udało się zapisać auto_clipboard w config.toml: {e}"),
    }

    let _ = ui_tx.send(());
}

pub fn toggle_auto_update(config: &Arc<RwLock<Config>>, ui_tx: &broadcast::Sender<()>) {
    let result = {
        let mut guard = match config.write() {
            Ok(g) => g,
            Err(_) => return,
        };
        guard.updates.auto_update = !guard.updates.auto_update;
        (guard.updates.auto_update, guard.save())
    };

    match result {
        (enabled, Ok(())) => {
            info!(
                "Automatyczne aktualizacje z GitHub Releases: {}",
                if enabled { "włączone" } else { "wyłączone" }
            );
        }
        (_, Err(e)) => error!("Nie udało się zapisać auto_update w config.toml: {e}"),
    }

    let _ = ui_tx.send(());
}

pub fn set_language(
    config: &Arc<RwLock<Config>>,
    lang: Language,
    ui_tx: &broadcast::Sender<()>,
) {
    let result = {
        let mut guard = match config.write() {
            Ok(g) => g,
            Err(_) => return,
        };
        guard.device.language = lang.code().to_string();
        if i18n::is_default_send_prefix(&guard.menu.send_prefix) {
            guard.menu.send_prefix = "auto".to_string();
        }
        guard.save()
    };

    match result {
        Ok(()) => info!("Zmieniono język interfejsu na: {}", lang.code()),
        Err(e) => error!("Nie udało się zapisać języka w config.toml: {e}"),
    }

    let _ = ui_tx.send(());
}

pub fn toggle_autostart(
    config: &Arc<RwLock<Config>>,
    autostart_state: &AtomicBool,
    ui_tx: &broadcast::Sender<()>,
) {
    let currently_enabled = autostart::is_enabled();
    let target = !currently_enabled;
    let (notifications, tr) = config
        .read()
        .map(|g| (g.device.notifications, g.tr()))
        .unwrap_or((true, i18n::strings(Language::En)));

    match autostart::set_enabled(target) {
        Ok(()) => {
            autostart_state.store(target, Ordering::Relaxed);
            if notifications {
                let body = if target {
                    tr.msg_autostart_enabled
                } else {
                    tr.msg_autostart_disabled
                };
                std::thread::spawn(move || send_notification("LanDrop", body));
            }
        }
        Err(e) => {
            autostart_state.store(autostart::is_enabled(), Ordering::Relaxed);
            error!("Błąd przełączania autostartu: {e}");
            if notifications {
                let title = tr.notif_autostart_title;
                std::thread::spawn(move || send_notification(title, &e));
            }
        }
    }

    let _ = ui_tx.send(());
}

/// Przeładowuje konfigurację z dysku, aktualizuje mDNS, dynamicznie restartuje port HTTP i odświeża skróty.
pub fn reload_config(
    config: &Arc<RwLock<Config>>,
    discovery: &DiscoveryHandle,
    port_tx: &watch::Sender<u16>,
    ui_tx: &broadcast::Sender<()>,
    on_shortcuts_changed: impl FnOnce(),
) {
    match Config::load_or_create() {
        Ok(new_cfg) => {
            let (old_name, old_port) = config
                .read()
                .map(|g| (g.device.name.clone(), g.device.port))
                .unwrap_or_default();

            if let Ok(mut guard) = config.write() {
                *guard = new_cfg.clone();
            }

            if new_cfg.device.port != old_port {
                let _ = port_tx.send(new_cfg.device.port);
            }

            if (new_cfg.device.name != old_name || new_cfg.device.port != old_port)
                && let Err(e) = discovery.register_service(&new_cfg)
            {
                error!("Błąd ponownej rejestracji mDNS po przeładowaniu configu: {e}");
            }

            on_shortcuts_changed();
            info!(
                "Przeładowano konfigurację z {}",
                Config::config_path().display()
            );
            if new_cfg.device.notifications {
                let msg = new_cfg.tr().msg_config_reloaded;
                std::thread::spawn(move || {
                    send_notification("LanDrop", msg);
                });
            }
            let _ = ui_tx.send(());
        }
        Err(e) => {
            error!("Nie udało się przeładować config.toml: {e}");
            let (notify, tr) = config
                .read()
                .map(|g| (g.device.notifications, g.tr()))
                .unwrap_or((true, i18n::strings(Language::En)));
            if notify {
                let title = tr.notif_config_error_title;
                let msg = format!("{} {e}", tr.msg_config_error_prefix);
                std::thread::spawn(move || {
                    send_notification(title, &msg);
                });
            }
        }
    }
}

/// Ładuje własną ikonę PNG/SVG z `theme.icon_path` lub generuje wbudowaną białą minimalistyczną ikonę RGBA.
pub fn load_icon_rgba(cfg: &Config) -> (Vec<u8>, u32, u32) {
    if let Some(path) = cfg.resolved_icon_path() {
        match load_custom_icon(&path) {
            Ok(img) => return img,
            Err(e) => {
                warn!(
                    "Nie udało się wczytać ikony {} ({e}) – używam wbudowanej ikony",
                    path.display()
                );
            }
        }
    }
    generate_fallback_icon()
}

fn load_custom_icon(path: &Path) -> Result<(Vec<u8>, u32, u32), String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    if ext == "svg" {
        let bytes = std::fs::read(path).map_err(|e| format!("odczyt SVG: {e}"))?;
        let opts = resvg::usvg::Options::default();
        let resolvers = resvg::usvg::Resolvers::default();
        let tree = resvg::usvg::Tree::from_data(&bytes, &opts, &resolvers)
            .map_err(|e| format!("parsowanie SVG: {e}"))?;

        let target: u32 = 44;
        let mut pixmap = resvg::tiny_skia::Pixmap::new(target, target)
            .ok_or_else(|| "błąd alokacji pixmapy".to_string())?;

        let size = tree.size();
        let scale = (target as f32 / size.width()).min(target as f32 / size.height());
        let tx = (target as f32 - size.width() * scale) * 0.5;
        let ty = (target as f32 - size.height() * scale) * 0.5;
        let transform =
            resvg::tiny_skia::Transform::from_scale(scale, scale).post_translate(tx, ty);

        resvg::render(&tree, transform, &mut pixmap.as_mut());

        // Konwersja premultiplied RGBA -> straight RGBA
        let mut rgba = pixmap.take();
        for px in rgba.as_chunks_mut::<4>().0 {
            let a = px[3];
            if a > 0 && a < 255 {
                let af = a as f32 / 255.0;
                px[0] = ((px[0] as f32 / af).round()).min(255.0) as u8;
                px[1] = ((px[1] as f32 / af).round()).min(255.0) as u8;
                px[2] = ((px[2] as f32 / af).round()).min(255.0) as u8;
            }
        }
        return Ok((rgba, target, target));
    }

    let img = image::open(path).map_err(|e| format!("dekodowanie PNG: {e}"))?;
    let resized = if img.width() > 64 || img.height() > 64 {
        img.resize(44, 44, image::imageops::FilterType::Lanczos3)
    } else {
        img
    };
    let rgba = resized.to_rgba8();
    let (w, h) = rgba.dimensions();
    Ok((rgba.into_raw(), w, h))
}

/// Generuje wbudowaną minimalistyczną białą ikonę RGBA 44×44 (czysty biały symbol wysyłania na przezroczystym tle).
pub fn generate_fallback_icon() -> (Vec<u8>, u32, u32) {
    let size: u32 = 44;
    let mut data = vec![0u8; (size * size * 4) as usize];

    let center = (size as f32 - 1.0) * 0.5;
    let scale = size as f32 * 0.42;
    let stroke = 0.115_f32;
    let feather = 1.2 / scale;

    let segments: [((f32, f32), (f32, f32)); 6] = [
        ((0.0, -0.58), (0.0, 0.24)),
        ((0.0, -0.62), (-0.38, -0.24)),
        ((0.0, -0.62), (0.38, -0.24)),
        ((-0.58, 0.22), (-0.58, 0.58)),
        ((-0.58, 0.58), (0.58, 0.58)),
        ((0.58, 0.22), (0.58, 0.58)),
    ];

    for y in 0..size {
        for x in 0..size {
            let p = ((x as f32 - center) / scale, (y as f32 - center) / scale);
            let mut min_dist = f32::MAX;
            for (a, b_pt) in segments {
                let d = dist_point_to_segment(p, a, b_pt) - stroke;
                if d < min_dist {
                    min_dist = d;
                }
            }

            let alpha = ((feather * 0.5 - min_dist) / feather).clamp(0.0, 1.0);
            if alpha <= 0.0 {
                continue;
            }

            let idx = ((y * size + x) * 4) as usize;
            data[idx] = 255;
            data[idx + 1] = 255;
            data[idx + 2] = 255;
            data[idx + 3] = (alpha * 255.0).round() as u8;
        }
    }

    (data, size, size)
}

fn dist_point_to_segment(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let abx = b.0 - a.0;
    let aby = b.1 - a.1;
    let apx = p.0 - a.0;
    let apy = p.1 - a.1;
    let len_sq = abx * abx + aby * aby;
    let t = if len_sq > 0.0 {
        ((apx * abx + apy * aby) / len_sq).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let dx = apx - abx * t;
    let dy = apy - aby * t;
    (dx * dx + dy * dy).sqrt()
}

// =============================================================================
// macOS (Ultra minimalistyczne menu paska menu: tao + tray-icon + muda)
// =============================================================================
#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use muda::{CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu};
    use std::collections::HashMap;
    use tao::event::Event;
    use tao::event_loop::{ControlFlow, EventLoopBuilder};
    use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
    use tray_icon::{Icon, TrayIconBuilder};

    #[derive(Debug)]
    enum TrayEvent {
        Menu(MenuEvent),
        Refresh,
        ReloadVisualsAndShortcuts,
        HotKeyId(u32),
        Shortcut(ShortcutAction),
        Quit,
    }

    enum MacMenuAction {
        SendFilesTo(Peer),
        SendFolderTo(Peer),
        SendClipboardTo(Peer),
        ActivateHistory(HistoryEntry),
        ClearHistory,
        ChangeDownloadDir,
        ToggleAskSaveLocation,
        ToggleAutoClipboard,
        ToggleAutostart,
        ToggleAutoUpdate,
        SetLanguage(Language),
        CheckUpdatesNow,
        OpenFolder,
        EditConfig,
        ReloadConfig,
        Quit,
    }

    fn build_tray_icon(cfg: &Config) -> Result<Icon, String> {
        let (rgba, width, height) = load_icon_rgba(cfg);
        Icon::from_rgba(rgba, width, height)
            .map_err(|e| format!("Błąd tworzenia ikony macOS: {e}"))
    }

    fn build_menu(
        cfg: &Config,
        peer_list: &[Peer],
        history_entries: &[HistoryEntry],
        autostart_enabled: bool,
    ) -> Result<(Menu, HashMap<MenuId, MacMenuAction>), String> {
        let tr = cfg.tr();
        let current_lang = cfg.language();
        let menu = Menu::new();
        let mut actions = HashMap::new();

        // 1. Urządzenia w sieci
        if peer_list.is_empty() {
            let empty_item = MenuItem::new(tr.no_peers, false, None);
            menu.append(&empty_item)
                .map_err(|e| format!("Błąd dodawania pozycji menu: {e}"))?;
        } else {
            for peer in peer_list {
                let label = format_peer_label(peer, cfg);
                let sub = Submenu::new(label, true);

                let send_files = MenuItem::new(
                    with_shortcut_hint(tr.send_files, cfg, &cfg.shortcuts.send_files),
                    true,
                    None,
                );
                actions.insert(send_files.id().clone(), MacMenuAction::SendFilesTo(peer.clone()));

                let send_folder = MenuItem::new(
                    with_shortcut_hint(tr.send_folder, cfg, &cfg.shortcuts.send_folder),
                    true,
                    None,
                );
                actions.insert(
                    send_folder.id().clone(),
                    MacMenuAction::SendFolderTo(peer.clone()),
                );

                let send_clip = MenuItem::new(
                    with_shortcut_hint(tr.send_clipboard, cfg, &cfg.shortcuts.send_clipboard),
                    true,
                    None,
                );
                actions.insert(
                    send_clip.id().clone(),
                    MacMenuAction::SendClipboardTo(peer.clone()),
                );

                sub.append(&send_files)
                    .and_then(|_| sub.append(&send_folder))
                    .and_then(|_| sub.append(&send_clip))
                    .map_err(|e| format!("Błąd budowania podmenu peera: {e}"))?;

                menu.append(&sub)
                    .map_err(|e| format!("Błąd dodawania podmenu peera: {e}"))?;
            }
        }

        menu.append(&PredefinedMenuItem::separator())
            .map_err(|e| format!("Błąd dodawania separatora: {e}"))?;

        // 2. Ostatnie transfery
        let hist_sub = Submenu::new(tr.recent_transfers, true);
        if history_entries.is_empty() {
            let empty = MenuItem::new(tr.no_recent_transfers, false, None);
            hist_sub
                .append(&empty)
                .map_err(|e| format!("Błąd podmenu historii: {e}"))?;
        } else {
            for entry in history_entries.iter().take(10) {
                let label =
                    entry.menu_label(&format_bytes(entry.bytes), tr.history_image_prefix);
                let item = MenuItem::new(label, true, None);
                actions.insert(
                    item.id().clone(),
                    MacMenuAction::ActivateHistory(entry.clone()),
                );
                hist_sub
                    .append(&item)
                    .map_err(|e| format!("Błąd dodawania wpisu historii: {e}"))?;
            }
            hist_sub
                .append(&PredefinedMenuItem::separator())
                .map_err(|e| format!("Błąd separatora historii: {e}"))?;
            let clear_item = MenuItem::new(tr.clear_history, true, None);
            actions.insert(clear_item.id().clone(), MacMenuAction::ClearHistory);
            hist_sub
                .append(&clear_item)
                .map_err(|e| format!("Błąd pozycji czyszczenia historii: {e}"))?;
        }
        menu.append(&hist_sub)
            .map_err(|e| format!("Błąd dodawania historii do menu: {e}"))?;

        // 3. Ustawienia (wszystkie opcje zwinięte w jedno czyste podmenu)
        let settings_sub = Submenu::new(tr.settings, true);

        let ask_item = CheckMenuItem::new(
            tr.ask_save_location,
            true,
            cfg.device.ask_save_location,
            None,
        );
        actions.insert(ask_item.id().clone(), MacMenuAction::ToggleAskSaveLocation);
        settings_sub
            .append(&ask_item)
            .map_err(|e| format!("Błąd dodawania opcji zapisu: {e}"))?;

        let clip_item = CheckMenuItem::new(
            tr.auto_clipboard,
            true,
            cfg.device.auto_clipboard,
            None,
        );
        actions.insert(clip_item.id().clone(), MacMenuAction::ToggleAutoClipboard);
        settings_sub
            .append(&clip_item)
            .map_err(|e| format!("Błąd dodawania opcji schowka: {e}"))?;

        let autostart_item = CheckMenuItem::new(
            tr.launch_at_login,
            true,
            autostart_enabled,
            None,
        );
        actions.insert(autostart_item.id().clone(), MacMenuAction::ToggleAutostart);
        settings_sub
            .append(&autostart_item)
            .map_err(|e| format!("Błąd dodawania opcji autostartu: {e}"))?;

        let autoupdate_item = CheckMenuItem::new(
            tr.auto_updates,
            true,
            cfg.updates.auto_update,
            None,
        );
        actions.insert(autoupdate_item.id().clone(), MacMenuAction::ToggleAutoUpdate);
        settings_sub
            .append(&autoupdate_item)
            .map_err(|e| format!("Błąd dodawania opcji aktualizacji: {e}"))?;

        // Podmenu wyboru języka
        let lang_sub = Submenu::new(tr.language_menu, true);
        let detected_name = i18n::detect_system_language().native_name();
        let auto_lang_item = CheckMenuItem::new(
            format!("{} ({detected_name})", tr.language_auto),
            true,
            current_lang == Language::Auto,
            None,
        );
        actions.insert(
            auto_lang_item.id().clone(),
            MacMenuAction::SetLanguage(Language::Auto),
        );
        lang_sub
            .append(&auto_lang_item)
            .and_then(|_| lang_sub.append(&PredefinedMenuItem::separator()))
            .map_err(|e| format!("Błąd podmenu języków: {e}"))?;

        for lang in Language::ALL {
            let item = CheckMenuItem::new(lang.native_name(), true, current_lang == lang, None);
            actions.insert(item.id().clone(), MacMenuAction::SetLanguage(lang));
            lang_sub
                .append(&item)
                .map_err(|e| format!("Błąd dodawania języka do menu: {e}"))?;
        }
        settings_sub
            .append(&lang_sub)
            .map_err(|e| format!("Błąd dodawania podmenu języków: {e}"))?;

        settings_sub
            .append(&PredefinedMenuItem::separator())
            .map_err(|e| format!("Błąd separatora ustawień: {e}"))?;

        let change_dir_item = MenuItem::new(
            format!("{} ({})...", tr.change_save_folder, cfg.device.download_dir),
            true,
            None,
        );
        actions.insert(change_dir_item.id().clone(), MacMenuAction::ChangeDownloadDir);
        settings_sub
            .append(&change_dir_item)
            .map_err(|e| format!("Błąd dodawania zmiany folderu: {e}"))?;

        if cfg.menu.show_open_folder {
            let open_item = MenuItem::new(tr.open_downloads_folder, true, None);
            actions.insert(open_item.id().clone(), MacMenuAction::OpenFolder);
            settings_sub
                .append(&open_item)
                .map_err(|e| format!("Błąd dodawania pozycji folderu: {e}"))?;
        }

        settings_sub
            .append(&PredefinedMenuItem::separator())
            .map_err(|e| format!("Błąd separatora ustawień: {e}"))?;

        let edit_cfg_item = MenuItem::new(tr.edit_config, true, None);
        actions.insert(edit_cfg_item.id().clone(), MacMenuAction::EditConfig);
        settings_sub
            .append(&edit_cfg_item)
            .map_err(|e| format!("Błąd dodawania edycji configu: {e}"))?;

        let reload_item = MenuItem::new(tr.reload_config, true, None);
        actions.insert(reload_item.id().clone(), MacMenuAction::ReloadConfig);
        settings_sub
            .append(&reload_item)
            .map_err(|e| format!("Błąd dodawania pozycji przeładowania: {e}"))?;

        let check_update_item = MenuItem::new(
            format!("{} (v{})", tr.check_updates, env!("CARGO_PKG_VERSION")),
            true,
            None,
        );
        actions.insert(check_update_item.id().clone(), MacMenuAction::CheckUpdatesNow);
        settings_sub
            .append(&check_update_item)
            .map_err(|e| format!("Błąd dodawania sprawdzania aktualizacji: {e}"))?;

        menu.append(&settings_sub)
            .map_err(|e| format!("Błąd dodawania podmenu ustawień: {e}"))?;

        menu.append(&PredefinedMenuItem::separator())
            .map_err(|e| format!("Błąd dodawania separatora: {e}"))?;

        // 4. Zakończ
        let quit_item = MenuItem::new(tr.quit, true, None);
        actions.insert(quit_item.id().clone(), MacMenuAction::Quit);
        menu.append(&quit_item)
            .map_err(|e| format!("Błąd dodawania pozycji zakończenia: {e}"))?;

        Ok((menu, actions))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn run(
        rt_handle: tokio::runtime::Handle,
        transfer_ctx: TransferContext,
        peers: PeerMap,
        discovery: Arc<DiscoveryHandle>,
        port_tx: watch::Sender<u16>,
        restart_flag: Arc<AtomicBool>,
        shutdown_tx: watch::Sender<bool>,
    ) -> Result<(), String> {
        let mut event_loop = EventLoopBuilder::<TrayEvent>::with_user_event().build();
        event_loop.set_activation_policy(ActivationPolicy::Accessory);

        let proxy = event_loop.create_proxy();

        let proxy_menu = proxy.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |event| {
            let _ = proxy_menu.send_event(TrayEvent::Menu(event));
        })));

        let proxy_hk = proxy.clone();
        GlobalShortcutController::install_event_forwarder(move |id| {
            let _ = proxy_hk.send_event(TrayEvent::HotKeyId(id));
        });

        let proxy_ipc = proxy.clone();
        crate::shortcuts::spawn_ipc_listener(&rt_handle, shutdown_tx.subscribe(), move |action| {
            let _ = proxy_ipc.send_event(TrayEvent::Shortcut(action));
        });

        let mut ui_rx = transfer_ctx.ui_tx.subscribe();
        let mut shutdown_rx = shutdown_tx.subscribe();
        let proxy_bg = proxy.clone();
        rt_handle.spawn(async move {
            loop {
                tokio::select! {
                    res = ui_rx.recv() => {
                        match res {
                            Ok(()) | Err(broadcast::error::RecvError::Lagged(_)) => {
                                if proxy_bg.send_event(TrayEvent::Refresh).is_err() {
                                    break;
                                }
                            }
                            Err(broadcast::error::RecvError::Closed) => break,
                        }
                    }
                    _ = shutdown_rx.wait_for(|v| *v) => {
                        let _ = proxy_bg.send_event(TrayEvent::Quit);
                        break;
                    }
                }
            }
        });

        let initial_cfg = transfer_ctx.config_snapshot();
        let initial_peers = sorted_peers(&peers);
        let initial_hist = transfer_ctx.history.list();
        let autostart_state = Arc::new(AtomicBool::new(autostart::is_enabled()));
        let mut last_icon_path = initial_cfg.theme.icon_path.clone();
        let (initial_menu, mut actions) = build_menu(
            &initial_cfg,
            &initial_peers,
            &initial_hist,
            autostart_state.load(Ordering::Relaxed),
        )?;
        let initial_icon = build_tray_icon(&initial_cfg)?;

        let mut shortcuts = GlobalShortcutController::new();
        shortcuts.apply(&initial_cfg.shortcuts);

        let use_template = initial_cfg.resolved_icon_path().is_none();

        let builder = TrayIconBuilder::new()
            .with_tooltip(format!("LanDrop – {}", initial_cfg.device.name))
            .with_menu(Box::new(initial_menu));
        let builder = if use_template {
            builder.with_icon_templated(initial_icon)
        } else {
            builder.with_icon(initial_icon)
        };

        let mut tray_icon = Some(
            builder
                .build()
                .map_err(|e| format!("Nie udało się utworzyć ikony paska menu macOS: {e}"))?,
        );

        info!("Ikona LanDrop aktywna na pasku menu macOS");

        event_loop.run(move |event, _, control_flow| {
            *control_flow = ControlFlow::Wait;

            match event {
                Event::UserEvent(TrayEvent::Refresh) => {
                    let cfg = transfer_ctx.config_snapshot();
                    let peer_list = sorted_peers(&peers);
                    let hist = transfer_ctx.history.list();

                    match build_menu(
                        &cfg,
                        &peer_list,
                        &hist,
                        autostart_state.load(Ordering::Relaxed),
                    ) {
                        Ok((new_menu, new_actions)) => {
                            actions = new_actions;
                            if let Some(ref tray) = tray_icon {
                                tray.set_menu(Some(Box::new(new_menu)));
                                let _ = tray.set_tooltip(Some(format!(
                                    "LanDrop – {}",
                                    cfg.device.name
                                )));
                                if cfg.theme.icon_path != last_icon_path {
                                    last_icon_path = cfg.theme.icon_path.clone();
                                    if let Ok(icon) = build_tray_icon(&cfg) {
                                        if cfg.resolved_icon_path().is_none() {
                                            let _ = tray.set_icon_templated(Some(icon));
                                        } else {
                                            let _ = tray.set_icon(Some(icon));
                                        }
                                    }
                                }
                            }
                        }
                        Err(e) => error!("Błąd odświeżania menu macOS: {e}"),
                    }
                }
                Event::UserEvent(TrayEvent::ReloadVisualsAndShortcuts) => {
                    let cfg = transfer_ctx.config_snapshot();
                    shortcuts.apply(&cfg.shortcuts);
                    autostart_state.store(autostart::is_enabled(), Ordering::Relaxed);
                    last_icon_path = cfg.theme.icon_path.clone();
                    if let Some(ref tray) = tray_icon
                        && let Ok(icon) = build_tray_icon(&cfg)
                    {
                        if cfg.resolved_icon_path().is_none() {
                            let _ = tray.set_icon_templated(Some(icon));
                        } else {
                            let _ = tray.set_icon(Some(icon));
                        }
                    }
                }
                Event::UserEvent(TrayEvent::HotKeyId(id)) => {
                    if let Some(action) = shortcuts.resolve_id(id) {
                        info!("Wyzwolono globalny skrót klawiszowy: {:?}", action);
                        dispatch_shortcut_action(action, &rt_handle, &peers, &transfer_ctx);
                    }
                }
                Event::UserEvent(TrayEvent::Shortcut(action)) => {
                    dispatch_shortcut_action(action, &rt_handle, &peers, &transfer_ctx);
                }
                Event::UserEvent(TrayEvent::Menu(menu_event)) => {
                    if let Some(action) = actions.get(menu_event.id()) {
                        match action {
                            MacMenuAction::SendFilesTo(peer) => {
                                let p = peer.clone();
                                let ctx = transfer_ctx.clone();
                                rt_handle.spawn(async move {
                                    client::pick_and_send_files(p, ctx).await;
                                });
                            }
                            MacMenuAction::SendFolderTo(peer) => {
                                let p = peer.clone();
                                let ctx = transfer_ctx.clone();
                                rt_handle.spawn(async move {
                                    client::pick_and_send_folder(p, ctx).await;
                                });
                            }
                            MacMenuAction::SendClipboardTo(peer) => {
                                let p = peer.clone();
                                let ctx = transfer_ctx.clone();
                                rt_handle.spawn(async move {
                                    client::send_clipboard(p, ctx).await;
                                });
                            }
                            MacMenuAction::ActivateHistory(entry) => {
                                let e = entry.clone();
                                std::thread::spawn(move || {
                                    if let Err(err) = activate_history_entry(&e) {
                                        warn!("Nie udało się otworzyć wpisu historii: {err}");
                                    }
                                });
                            }
                            MacMenuAction::ClearHistory => {
                                transfer_ctx.history.clear();
                                let _ = transfer_ctx.ui_tx.send(());
                            }
                            MacMenuAction::ChangeDownloadDir => {
                                let cfg = transfer_ctx.config.clone();
                                let ui = transfer_ctx.ui_tx.clone();
                                rt_handle.spawn(async move {
                                    change_download_dir(cfg, ui).await;
                                });
                            }
                            MacMenuAction::ToggleAskSaveLocation => {
                                toggle_ask_save_location(
                                    &transfer_ctx.config,
                                    &transfer_ctx.ui_tx,
                                );
                            }
                            MacMenuAction::ToggleAutoClipboard => {
                                toggle_auto_clipboard(
                                    &transfer_ctx.config,
                                    &transfer_ctx.ui_tx,
                                );
                            }
                            MacMenuAction::ToggleAutostart => {
                                toggle_autostart(
                                    &transfer_ctx.config,
                                    &autostart_state,
                                    &transfer_ctx.ui_tx,
                                );
                            }
                            MacMenuAction::ToggleAutoUpdate => {
                                toggle_auto_update(&transfer_ctx.config, &transfer_ctx.ui_tx);
                            }
                            MacMenuAction::SetLanguage(lang) => {
                                set_language(&transfer_ctx.config, *lang, &transfer_ctx.ui_tx);
                            }
                            MacMenuAction::CheckUpdatesNow => {
                                let cfg = transfer_ctx.config.clone();
                                let rf = restart_flag.clone();
                                let stx = shutdown_tx.clone();
                                rt_handle.spawn(async move {
                                    updater::check_and_update(cfg, true, rf, stx).await;
                                });
                            }
                            MacMenuAction::OpenFolder => {
                                open_download_folder(&transfer_ctx.config_snapshot());
                            }
                            MacMenuAction::EditConfig => {
                                open_config_file();
                            }
                            MacMenuAction::ReloadConfig => {
                                let p = proxy.clone();
                                reload_config(
                                    &transfer_ctx.config,
                                    &discovery,
                                    &port_tx,
                                    &transfer_ctx.ui_tx,
                                    move || {
                                        let _ = p.send_event(TrayEvent::ReloadVisualsAndShortcuts);
                                    },
                                );
                            }
                            MacMenuAction::Quit => {
                                let _ = shutdown_tx.send(true);
                                let _ = proxy.send_event(TrayEvent::Quit);
                            }
                        }
                    }
                }
                Event::UserEvent(TrayEvent::Quit) => {
                    info!("Zamykanie aplikacji LanDrop (macOS)...");
                    tray_icon.take();
                    *control_flow = ControlFlow::Exit;
                }
                _ => {}
            }
        });
    }
}

// =============================================================================
// Linux (KDE Plasma / StatusNotifierItem przez ksni – ultra minimalistyczne menu)
// =============================================================================
#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use ksni::TrayMethods;
    use std::sync::Mutex;

    struct LandropKsniTray {
        rt_handle: tokio::runtime::Handle,
        transfer_ctx: TransferContext,
        peers: PeerMap,
        discovery: Arc<DiscoveryHandle>,
        port_tx: watch::Sender<u16>,
        restart_flag: Arc<AtomicBool>,
        shutdown_tx: watch::Sender<bool>,
        autostart_state: Arc<AtomicBool>,
        icon_dirty: Arc<AtomicBool>,
        shortcuts: Arc<Mutex<GlobalShortcutController>>,
        wayland_portal_task: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>>,
        snapshot_config: Config,
        snapshot_peers: Vec<Peer>,
        snapshot_history: Vec<HistoryEntry>,
        snapshot_autostart: bool,
        snapshot_icon: ksni::Icon,
    }

    impl LandropKsniTray {
        fn build_ksni_icon(cfg: &Config) -> ksni::Icon {
            let (mut rgba, width, height) = load_icon_rgba(cfg);
            for px in rgba.as_chunks_mut::<4>().0 {
                px.rotate_right(1);
            }
            ksni::Icon {
                width: width as i32,
                height: height as i32,
                data: rgba,
            }
        }
    }

    fn escape_dbusmenu(label: &str) -> String {
        label.replace('_', "__")
    }

    impl ksni::Tray for LandropKsniTray {
        const MENU_ON_ACTIVATE: bool = true;

        fn id(&self) -> String {
            "landrop".to_string()
        }

        fn category(&self) -> ksni::Category {
            ksni::Category::ApplicationStatus
        }

        fn title(&self) -> String {
            format!("LanDrop – {}", self.snapshot_config.device.name)
        }

        fn tool_tip(&self) -> ksni::ToolTip {
            let tr = self.snapshot_config.tr();
            let count = self.snapshot_peers.len();
            let desc = if count == 0 {
                format!(
                    "{} • {}",
                    self.snapshot_config.device.name, tr.tooltip_no_peers
                )
            } else {
                format!(
                    "{} • {} {count}",
                    self.snapshot_config.device.name, tr.tooltip_peers_count
                )
            };
            ksni::ToolTip {
                title: "LanDrop".to_string(),
                description: desc,
                ..Default::default()
            }
        }

        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            vec![self.snapshot_icon.clone()]
        }

        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            use ksni::menu::*;

            let tr = self.snapshot_config.tr();
            let current_lang = self.snapshot_config.language();
            let mut items: Vec<MenuItem<Self>> = Vec::new();

            // 1. Urządzenia w sieci
            if self.snapshot_peers.is_empty() {
                items.push(
                    StandardItem {
                        label: escape_dbusmenu(tr.no_peers),
                        enabled: false,
                        ..Default::default()
                    }
                    .into(),
                );
            } else {
                for peer in &self.snapshot_peers {
                    let label = escape_dbusmenu(&format_peer_label(peer, &self.snapshot_config));
                    let p_files = peer.clone();
                    let p_folder = peer.clone();
                    let p_clip = peer.clone();

                    items.push(
                        Submenu {
                            label,
                            icon_name: "computer".to_string(),
                            submenu: vec![
                                StandardItem {
                                    label: escape_dbusmenu(&with_shortcut_hint(
                                        tr.send_files,
                                        &self.snapshot_config,
                                        &self.snapshot_config.shortcuts.send_files,
                                    )),
                                    icon_name: "document-send".to_string(),
                                    activate: Box::new(move |this: &mut Self, _| {
                                        let p = p_files.clone();
                                        let ctx = this.transfer_ctx.clone();
                                        this.rt_handle.spawn(async move {
                                            client::pick_and_send_files(p, ctx).await;
                                        });
                                    }),
                                    ..Default::default()
                                }
                                .into(),
                                StandardItem {
                                    label: escape_dbusmenu(&with_shortcut_hint(
                                        tr.send_folder,
                                        &self.snapshot_config,
                                        &self.snapshot_config.shortcuts.send_folder,
                                    )),
                                    icon_name: "folder-open".to_string(),
                                    activate: Box::new(move |this: &mut Self, _| {
                                        let p = p_folder.clone();
                                        let ctx = this.transfer_ctx.clone();
                                        this.rt_handle.spawn(async move {
                                            client::pick_and_send_folder(p, ctx).await;
                                        });
                                    }),
                                    ..Default::default()
                                }
                                .into(),
                                StandardItem {
                                    label: escape_dbusmenu(&with_shortcut_hint(
                                        tr.send_clipboard,
                                        &self.snapshot_config,
                                        &self.snapshot_config.shortcuts.send_clipboard,
                                    )),
                                    icon_name: "edit-paste".to_string(),
                                    activate: Box::new(move |this: &mut Self, _| {
                                        let p = p_clip.clone();
                                        let ctx = this.transfer_ctx.clone();
                                        this.rt_handle.spawn(async move {
                                            client::send_clipboard(p, ctx).await;
                                        });
                                    }),
                                    ..Default::default()
                                }
                                .into(),
                            ],
                            ..Default::default()
                        }
                        .into(),
                    );
                }
            }

            items.push(MenuItem::Separator);

            // 2. Ostatnie transfery
            let mut hist_items: Vec<MenuItem<Self>> = Vec::new();
            if self.snapshot_history.is_empty() {
                hist_items.push(
                    StandardItem {
                        label: escape_dbusmenu(tr.no_recent_transfers),
                        enabled: false,
                        ..Default::default()
                    }
                    .into(),
                );
            } else {
                for entry in self.snapshot_history.iter().take(10) {
                    let label = escape_dbusmenu(&entry.menu_label(
                        &format_bytes(entry.bytes),
                        tr.history_image_prefix,
                    ));
                    let entry_clone = entry.clone();
                    hist_items.push(
                        StandardItem {
                            label,
                            activate: Box::new(move |_this: &mut Self, _| {
                                let e = entry_clone.clone();
                                std::thread::spawn(move || {
                                    if let Err(err) = activate_history_entry(&e) {
                                        warn!("Nie udało się otworzyć wpisu historii: {err}");
                                    }
                                });
                            }),
                            ..Default::default()
                        }
                        .into(),
                    );
                }
                hist_items.push(MenuItem::Separator);
                hist_items.push(
                    StandardItem {
                        label: escape_dbusmenu(tr.clear_history),
                        icon_name: "edit-clear".to_string(),
                        activate: Box::new(|this: &mut Self, _| {
                            this.transfer_ctx.history.clear();
                            let _ = this.transfer_ctx.ui_tx.send(());
                        }),
                        ..Default::default()
                    }
                    .into(),
                );
            }

            items.push(
                Submenu {
                    label: escape_dbusmenu(tr.recent_transfers),
                    icon_name: "document-open-recent".to_string(),
                    submenu: hist_items,
                    ..Default::default()
                }
                .into(),
            );

            // Podmenu wyboru języka
            let detected_name = i18n::detect_system_language().native_name();
            let mut lang_items: Vec<MenuItem<Self>> = vec![
                CheckmarkItem {
                    label: escape_dbusmenu(&format!("{} ({detected_name})", tr.language_auto)),
                    checked: current_lang == Language::Auto,
                    activate: Box::new(|this: &mut Self, _| {
                        set_language(
                            &this.transfer_ctx.config,
                            Language::Auto,
                            &this.transfer_ctx.ui_tx,
                        );
                    }),
                    ..Default::default()
                }
                .into(),
                MenuItem::Separator,
            ];
            for lang in Language::ALL {
                lang_items.push(
                    CheckmarkItem {
                        label: escape_dbusmenu(lang.native_name()),
                        checked: current_lang == lang,
                        activate: Box::new(move |this: &mut Self, _| {
                            set_language(
                                &this.transfer_ctx.config,
                                lang,
                                &this.transfer_ctx.ui_tx,
                            );
                        }),
                        ..Default::default()
                    }
                    .into(),
                );
            }

            // 3. Ustawienia (wszystkie opcje zwinięte w jedno czyste podmenu)
            let mut settings_items: Vec<MenuItem<Self>> = vec![
                CheckmarkItem {
                    label: escape_dbusmenu(tr.ask_save_location),
                    checked: self.snapshot_config.device.ask_save_location,
                    activate: Box::new(|this: &mut Self, _| {
                        toggle_ask_save_location(
                            &this.transfer_ctx.config,
                            &this.transfer_ctx.ui_tx,
                        );
                    }),
                    ..Default::default()
                }
                .into(),
                CheckmarkItem {
                    label: escape_dbusmenu(tr.auto_clipboard),
                    checked: self.snapshot_config.device.auto_clipboard,
                    activate: Box::new(|this: &mut Self, _| {
                        toggle_auto_clipboard(
                            &this.transfer_ctx.config,
                            &this.transfer_ctx.ui_tx,
                        );
                    }),
                    ..Default::default()
                }
                .into(),
                CheckmarkItem {
                    label: escape_dbusmenu(tr.launch_at_login),
                    checked: self.snapshot_autostart,
                    activate: Box::new(|this: &mut Self, _| {
                        toggle_autostart(
                            &this.transfer_ctx.config,
                            &this.autostart_state,
                            &this.transfer_ctx.ui_tx,
                        );
                    }),
                    ..Default::default()
                }
                .into(),
                CheckmarkItem {
                    label: escape_dbusmenu(tr.auto_updates),
                    checked: self.snapshot_config.updates.auto_update,
                    activate: Box::new(|this: &mut Self, _| {
                        toggle_auto_update(&this.transfer_ctx.config, &this.transfer_ctx.ui_tx);
                    }),
                    ..Default::default()
                }
                .into(),
                Submenu {
                    label: escape_dbusmenu(tr.language_menu),
                    icon_name: "preferences-desktop-locale".to_string(),
                    submenu: lang_items,
                    ..Default::default()
                }
                .into(),
                MenuItem::Separator,
                StandardItem {
                    label: escape_dbusmenu(&format!(
                        "{} ({})...",
                        tr.change_save_folder, self.snapshot_config.device.download_dir
                    )),
                    icon_name: "folder-new".to_string(),
                    activate: Box::new(|this: &mut Self, _| {
                        let cfg = this.transfer_ctx.config.clone();
                        let ui = this.transfer_ctx.ui_tx.clone();
                        this.rt_handle.spawn(async move {
                            change_download_dir(cfg, ui).await;
                        });
                    }),
                    ..Default::default()
                }
                .into(),
            ];

            if self.snapshot_config.menu.show_open_folder {
                settings_items.push(
                    StandardItem {
                        label: escape_dbusmenu(tr.open_downloads_folder),
                        icon_name: "folder-download".to_string(),
                        activate: Box::new(|this: &mut Self, _| {
                            open_download_folder(&this.snapshot_config);
                        }),
                        ..Default::default()
                    }
                    .into(),
                );
            }

            settings_items.push(MenuItem::Separator);
            settings_items.push(
                StandardItem {
                    label: escape_dbusmenu(tr.edit_config),
                    icon_name: "document-edit".to_string(),
                    activate: Box::new(|_this: &mut Self, _| {
                        open_config_file();
                    }),
                    ..Default::default()
                }
                .into(),
            );
            settings_items.push(
                StandardItem {
                    label: escape_dbusmenu(tr.reload_config),
                    icon_name: "view-refresh".to_string(),
                    activate: Box::new(|this: &mut Self, _| {
                        let sc_lock = this.shortcuts.clone();
                        let portal_lock = this.wayland_portal_task.clone();
                        let cfg_ref = this.transfer_ctx.config.clone();
                        let rt = this.rt_handle.clone();
                        let peers_c = this.peers.clone();
                        let ctx_c = this.transfer_ctx.clone();
                        let autostart_state = this.autostart_state.clone();
                        let icon_dirty = this.icon_dirty.clone();
                        reload_config(
                            &this.transfer_ctx.config,
                            &this.discovery,
                            &this.port_tx,
                            &this.transfer_ctx.ui_tx,
                            move || {
                                autostart_state.store(autostart::is_enabled(), Ordering::Relaxed);
                                icon_dirty.store(true, Ordering::Relaxed);
                                if let Ok(cfg) = cfg_ref.read() {
                                    if let Ok(mut sc) = sc_lock.lock() {
                                        sc.apply(&cfg.shortcuts);
                                    }
                                    if let Ok(mut slot) = portal_lock.lock() {
                                        if let Some(handle) = slot.take() {
                                            handle.abort();
                                        }
                                        let rt_p = rt.clone();
                                        let peers_p = peers_c.clone();
                                        let ctx_p = ctx_c.clone();
                                        *slot = crate::shortcuts::spawn_wayland_portal_shortcuts(
                                            &rt,
                                            cfg.shortcuts.clone(),
                                            cfg.language(),
                                            move |action| {
                                                dispatch_shortcut_action(
                                                    action, &rt_p, &peers_p, &ctx_p,
                                                );
                                            },
                                        );
                                    }
                                }
                            },
                        );
                    }),
                    ..Default::default()
                }
                .into(),
            );
            settings_items.push(
                StandardItem {
                    label: escape_dbusmenu(&format!(
                        "{} (v{})",
                        tr.check_updates,
                        env!("CARGO_PKG_VERSION")
                    )),
                    icon_name: "system-software-update".to_string(),
                    activate: Box::new(|this: &mut Self, _| {
                        let cfg = this.transfer_ctx.config.clone();
                        let rf = this.restart_flag.clone();
                        let stx = this.shutdown_tx.clone();
                        this.rt_handle.spawn(async move {
                            updater::check_and_update(cfg, true, rf, stx).await;
                        });
                    }),
                    ..Default::default()
                }
                .into(),
            );

            items.push(
                Submenu {
                    label: escape_dbusmenu(tr.settings),
                    icon_name: "configure".to_string(),
                    submenu: settings_items,
                    ..Default::default()
                }
                .into(),
            );

            items.push(MenuItem::Separator);

            // 4. Zakończ
            items.push(
                StandardItem {
                    label: escape_dbusmenu(tr.quit),
                    icon_name: "application-exit".to_string(),
                    activate: Box::new(|this: &mut Self, _| {
                        let _ = this.shutdown_tx.send(true);
                    }),
                    ..Default::default()
                }
                .into(),
            );

            items
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn run(
        rt_handle: tokio::runtime::Handle,
        transfer_ctx: TransferContext,
        peers: PeerMap,
        discovery: Arc<DiscoveryHandle>,
        port_tx: watch::Sender<u16>,
        restart_flag: Arc<AtomicBool>,
        shutdown_tx: watch::Sender<bool>,
    ) -> Result<(), String> {
        let initial_cfg = transfer_ctx.config_snapshot();

        let shortcuts = Arc::new(Mutex::new(GlobalShortcutController::new()));
        if let Ok(mut sc) = shortcuts.lock() {
            sc.apply(&initial_cfg.shortcuts);
        }

        {
            let sc_ref = shortcuts.clone();
            let rt_hk = rt_handle.clone();
            let peers_hk = peers.clone();
            let ctx_hk = transfer_ctx.clone();
            GlobalShortcutController::install_event_forwarder(move |id| {
                let action = sc_ref.lock().ok().and_then(|s| s.resolve_id(id));
                if let Some(action) = action {
                    info!("Wyzwolono globalny skrót klawiszowy: {:?}", action);
                    dispatch_shortcut_action(action, &rt_hk, &peers_hk, &ctx_hk);
                }
            });
        }

        let wayland_portal_task = {
            let rt_p = rt_handle.clone();
            let peers_p = peers.clone();
            let ctx_p = transfer_ctx.clone();
            let handle = crate::shortcuts::spawn_wayland_portal_shortcuts(
                &rt_handle,
                initial_cfg.shortcuts.clone(),
                initial_cfg.language(),
                move |action| {
                    dispatch_shortcut_action(action, &rt_p, &peers_p, &ctx_p);
                },
            );
            Arc::new(Mutex::new(handle))
        };

        {
            let rt_i = rt_handle.clone();
            let peers_i = peers.clone();
            let ctx_i = transfer_ctx.clone();
            crate::shortcuts::spawn_ipc_listener(&rt_handle, shutdown_tx.subscribe(), move |action| {
                dispatch_shortcut_action(action, &rt_i, &peers_i, &ctx_i);
            });
        }

        let mut ui_rx = transfer_ctx.ui_tx.subscribe();
        let mut shutdown_rx = shutdown_tx.subscribe();
        let rt_clone = rt_handle.clone();
        let autostart_state = Arc::new(AtomicBool::new(autostart::is_enabled()));
        let icon_dirty = Arc::new(AtomicBool::new(false));
        let mut last_icon_path = initial_cfg.theme.icon_path.clone();

        rt_handle.block_on(async move {
            let initial_peers = sorted_peers(&peers);
            let initial_history = transfer_ctx.history.list();
            let initial_icon = LandropKsniTray::build_ksni_icon(&initial_cfg);

            let tray = LandropKsniTray {
                rt_handle: rt_clone,
                transfer_ctx: transfer_ctx.clone(),
                peers: peers.clone(),
                discovery,
                port_tx,
                restart_flag,
                shutdown_tx,
                autostart_state: autostart_state.clone(),
                icon_dirty: icon_dirty.clone(),
                shortcuts,
                wayland_portal_task: wayland_portal_task.clone(),
                snapshot_config: initial_cfg,
                snapshot_peers: initial_peers,
                snapshot_history: initial_history,
                snapshot_autostart: autostart_state.load(Ordering::Relaxed),
                snapshot_icon: initial_icon,
            };

            let handle = tray
                .assume_sni_available(true)
                .spawn()
                .await
                .map_err(|e| format!("Nie udało się zarejestrować ikony ksni w zasobniku: {e}"))?;

            info!("Ikona LanDrop zarejestrowana w zasobniku systemowym (StatusNotifierItem/ksni)");

            loop {
                let should_update = tokio::select! {
                    res = ui_rx.recv() => match res {
                        Ok(()) | Err(broadcast::error::RecvError::Lagged(_)) => true,
                        Err(broadcast::error::RecvError::Closed) => break,
                    },
                    _ = shutdown_rx.wait_for(|v| *v) => break,
                };

                if should_update {
                    let new_cfg = transfer_ctx.config_snapshot();
                    let new_peers = sorted_peers(&peers);
                    let new_history = transfer_ctx.history.list();
                    let new_autostart = autostart_state.load(Ordering::Relaxed);
                    let rebuild_icon = icon_dirty.swap(false, Ordering::Relaxed)
                        || new_cfg.theme.icon_path != last_icon_path;
                    let new_icon = if rebuild_icon {
                        last_icon_path = new_cfg.theme.icon_path.clone();
                        Some(LandropKsniTray::build_ksni_icon(&new_cfg))
                    } else {
                        None
                    };
                    let _ = handle
                        .update(move |t: &mut LandropKsniTray| {
                            t.snapshot_config = new_cfg;
                            t.snapshot_peers = new_peers;
                            t.snapshot_history = new_history;
                            t.snapshot_autostart = new_autostart;
                            if let Some(icon) = new_icon {
                                t.snapshot_icon = icon;
                            }
                        })
                        .await;
                }
            }

            if let Ok(mut slot) = wayland_portal_task.lock()
                && let Some(portal_handle) = slot.take()
            {
                portal_handle.abort();
            }

            info!("Zamykanie zasobnika systemowego Linux...");
            handle.shutdown().await;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr};

    #[test]
    fn fallback_icon_dimensions_and_color() {
        let (rgba, w, h) = generate_fallback_icon();
        assert_eq!(w, 44);
        assert_eq!(h, 44);
        assert_eq!(rgba.len(), (w * h * 4) as usize);
        let center_idx = (((h / 2) * w + (w / 2)) * 4) as usize;
        assert_eq!(rgba[center_idx], 255);
        assert_eq!(rgba[center_idx + 1], 255);
        assert_eq!(rgba[center_idx + 2], 255);
        assert!(rgba[center_idx + 3] > 200);
        assert_eq!(rgba[3], 0);
    }

    #[test]
    fn formats_peer_label_with_and_without_ip() {
        let mut cfg = Config::default();
        cfg.device.language = "pl".to_string();
        let peer = Peer {
            fullname: "Mac-mini._landrop._tcp.local.".to_string(),
            name: "Mac-mini".to_string(),
            ip: IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10)),
            port: 8765,
            version: None,
        };
        assert_eq!(format_peer_label(&peer, &cfg), "Wyślij do: Mac-mini");
        cfg.device.language = "en".to_string();
        assert_eq!(format_peer_label(&peer, &cfg), "Send to: Mac-mini");
        cfg.menu.show_ip = true;
        assert_eq!(
            format_peer_label(&peer, &cfg),
            "Send to: Mac-mini (192.168.1.10)"
        );
    }
}
