use crate::client::{self, send_notification};
use crate::config::Config;
use crate::discovery::{DiscoveryHandle, Peer, PeerMap};
use std::collections::HashMap;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use tokio::sync::{RwLock, broadcast, watch};
use tracing::{error, info, warn};

/// Uruchamia główną pętlę zasobnika systemowego / paska menu na głównym wątku.
pub fn run_tray(
    rt_handle: tokio::runtime::Handle,
    config: Arc<RwLock<Config>>,
    peers: PeerMap,
    discovery: Arc<DiscoveryHandle>,
    ui_tx: broadcast::Sender<()>,
    shutdown_tx: watch::Sender<bool>,
) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        linux::run(rt_handle, config, peers, discovery, ui_tx, shutdown_tx)
    }

    #[cfg(target_os = "macos")]
    {
        macos::run(rt_handle, config, peers, discovery, ui_tx, shutdown_tx)
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (config, peers, ui_tx);
        let mut shutdown_rx = shutdown_tx.subscribe();
        rt_handle.block_on(async move {
            let _ = shutdown_rx.wait_for(|v| *v).await;
            discovery.shutdown();
        });
        Ok(())
    }
}

fn format_peer_label(peer: &Peer, cfg: &Config) -> String {
    let prefix = cfg.menu.send_prefix.trim();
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

fn sorted_peers(peers_map: &HashMap<String, Peer>) -> Vec<Peer> {
    let mut list: Vec<Peer> = peers_map.values().cloned().collect();
    list.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.ip.cmp(&b.ip))
    });
    list
}

fn open_download_folder(cfg: &Config) {
    let dir = match cfg.ensure_download_dir() {
        Ok(d) => d,
        Err(e) => {
            error!("Nie udało się utworzyć katalogu pobranych: {e}");
            return;
        }
    };

    #[cfg(target_os = "macos")]
    let cmd = "open";
    #[cfg(target_os = "linux")]
    let cmd = "xdg-open";
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let cmd = "xdg-open";

    info!("Otwieranie katalogu pobranych: {}", dir.display());
    if let Err(e) = Command::new(cmd).arg(&dir).spawn() {
        error!("Nie udało się uruchomić '{cmd}' dla {}: {e}", dir.display());
    }
}

async fn reload_config(
    config: &Arc<RwLock<Config>>,
    discovery: &DiscoveryHandle,
    ui_tx: &broadcast::Sender<()>,
) {
    match Config::load_or_create() {
        Ok(new_cfg) => {
            let (old_name, old_port) = {
                let guard = config.read().await;
                (guard.device.name.clone(), guard.device.port)
            };

            {
                let mut guard = config.write().await;
                *guard = new_cfg.clone();
            }

            if new_cfg.device.name != old_name || new_cfg.device.port != old_port {
                if let Err(e) = discovery.register_service(&new_cfg) {
                    error!("Błąd ponownej rejestracji mDNS po przeładowaniu configu: {e}");
                }
                if new_cfg.device.port != old_port {
                    warn!(
                        "Zmieniono port z {old_port} na {} – nowy port serwera HTTP zadziała po restarcie aplikacji.",
                        new_cfg.device.port
                    );
                }
            }

            info!("Przeładowano konfigurację z {}", Config::config_path().display());
            if new_cfg.device.notifications {
                tokio::task::spawn_blocking(|| {
                    send_notification("LanDrop", "Przeładowano plik config.toml");
                });
            }
            let _ = ui_tx.send(());
        }
        Err(e) => {
            error!("Nie udało się przeładować config.toml: {e}");
            let notify = config.read().await.device.notifications;
            if notify {
                let msg = format!("Błąd config.toml: {e}");
                tokio::task::spawn_blocking(move || {
                    send_notification("LanDrop – błąd konfiguracji", &msg);
                });
            }
        }
    }
}

/// Ładuje własną ikonę PNG/SVG z `theme.icon_path` lub generuje wbudowaną minimalistyczną ikonę RGBA.
fn load_icon_rgba(cfg: &Config) -> (Vec<u8>, u32, u32) {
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
    generate_fallback_icon(&cfg.theme.accent)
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
        let transform = resvg::tiny_skia::Transform::from_scale(scale, scale).post_translate(tx, ty);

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

/// Generuje wbudowaną minimalistyczną ikonę RGBA 44×44 (kółko w kolorze akcentu + biała strzałka transferu).
fn generate_fallback_icon(accent_hex: &str) -> (Vec<u8>, u32, u32) {
    let size: u32 = 44;
    let (ar, ag, ab) = parse_hex_rgb(accent_hex);
    let mut data = vec![0u8; (size * size * 4) as usize];

    let center = (size as f32 - 1.0) * 0.5;
    let radius = size as f32 * 0.44;

    for y in 0..size {
        for x in 0..size {
            let fx = x as f32;
            let fy = y as f32;
            let dx = fx - center;
            let dy = fy - center;
            let dist = (dx * dx + dy * dy).sqrt();

            // Antyaliasing krawędzi kółka
            let circle_alpha = (radius + 0.7 - dist).clamp(0.0, 1.0);
            if circle_alpha <= 0.0 {
                continue;
            }

            // Minimalistyczna biała strzałka przesyłania w środku (trzon + grot + linia bazy)
            let nx = dx / radius;
            let ny = dy / radius;

            let in_shaft = nx.abs() <= 0.14 && (-0.42..=0.22).contains(&ny);
            let in_head = (-0.58..=-0.05).contains(&ny)
                && nx.abs() <= ((ny + 0.58) * 1.05).max(0.0)
                && (ny + 0.58) >= nx.abs() * 0.85;
            let in_base = nx.abs() <= 0.44 && (0.36..=0.50).contains(&ny);

            let is_symbol = in_shaft || in_head || in_base;
            let idx = ((y * size + x) * 4) as usize;
            if is_symbol {
                data[idx] = 255;
                data[idx + 1] = 255;
                data[idx + 2] = 255;
                data[idx + 3] = (circle_alpha * 255.0).round() as u8;
            } else {
                data[idx] = ar;
                data[idx + 1] = ag;
                data[idx + 2] = ab;
                data[idx + 3] = (circle_alpha * 255.0).round() as u8;
            }
        }
    }

    (data, size, size)
}

fn parse_hex_rgb(hex: &str) -> (u8, u8, u8) {
    let clean = hex.trim().trim_start_matches('#');
    if clean.len() == 6
        && let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&clean[0..2], 16),
            u8::from_str_radix(&clean[2..4], 16),
            u8::from_str_radix(&clean[4..6], 16),
        )
    {
        return (r, g, b);
    }
    (59, 130, 246) // domyślny #3b82f6
}

// =============================================================================
// Linux (KDE Plasma / StatusNotifierItem przez ksni – bez GTK)
// =============================================================================
#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use ksni::TrayMethods;

    struct LandropKsniTray {
        rt_handle: tokio::runtime::Handle,
        config: Arc<RwLock<Config>>,
        discovery: Arc<DiscoveryHandle>,
        ui_tx: broadcast::Sender<()>,
        shutdown_tx: watch::Sender<bool>,
        snapshot_config: Config,
        snapshot_peers: Vec<Peer>,
        snapshot_icon: ksni::Icon,
    }

    impl LandropKsniTray {
        fn build_ksni_icon(cfg: &Config) -> ksni::Icon {
            let (mut rgba, width, height) = load_icon_rgba(cfg);
            // StatusNotifierItem wymaga formatu ARGB32 (big-endian: A, R, G, B)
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
            let count = self.snapshot_peers.len();
            let desc = if count == 0 {
                format!(
                    "{} • brak urządzeń w sieci",
                    self.snapshot_config.device.name
                )
            } else {
                format!(
                    "{} • wykryte urządzenia: {count}",
                    self.snapshot_config.device.name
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

            let mut items: Vec<MenuItem<Self>> = Vec::new();

            if self.snapshot_peers.is_empty() {
                items.push(
                    StandardItem {
                        label: "Brak urządzeń w sieci".to_string(),
                        enabled: false,
                        ..Default::default()
                    }
                    .into(),
                );
            } else {
                for peer in &self.snapshot_peers {
                    let label = escape_dbusmenu(&format_peer_label(peer, &self.snapshot_config));
                    let target_peer = peer.clone();
                    items.push(
                        StandardItem {
                            label,
                            icon_name: "document-send".to_string(),
                            activate: Box::new(move |this: &mut Self, _| {
                                let p = target_peer.clone();
                                let cfg = this.config.clone();
                                this.rt_handle.spawn(async move {
                                    client::pick_and_send_file(p, cfg).await;
                                });
                            }),
                            ..Default::default()
                        }
                        .into(),
                    );
                }
            }

            items.push(MenuItem::Separator);

            if self.snapshot_config.menu.show_open_folder {
                items.push(
                    StandardItem {
                        label: "Otwórz folder pobranych".to_string(),
                        icon_name: "folder-download".to_string(),
                        activate: Box::new(|this: &mut Self, _| {
                            open_download_folder(&this.snapshot_config);
                        }),
                        ..Default::default()
                    }
                    .into(),
                );
            }

            items.push(
                StandardItem {
                    label: "Przeładuj config".to_string(),
                    icon_name: "view-refresh".to_string(),
                    activate: Box::new(|this: &mut Self, _| {
                        let cfg = this.config.clone();
                        let disc = this.discovery.clone();
                        let ui = this.ui_tx.clone();
                        this.rt_handle.spawn(async move {
                            reload_config(&cfg, &disc, &ui).await;
                        });
                    }),
                    ..Default::default()
                }
                .into(),
            );

            items.push(
                StandardItem {
                    label: "Zakończ".to_string(),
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

    pub fn run(
        rt_handle: tokio::runtime::Handle,
        config: Arc<RwLock<Config>>,
        peers: PeerMap,
        discovery: Arc<DiscoveryHandle>,
        ui_tx: broadcast::Sender<()>,
        shutdown_tx: watch::Sender<bool>,
    ) -> Result<(), String> {
        let mut ui_rx = ui_tx.subscribe();
        let mut shutdown_rx = shutdown_tx.subscribe();

        rt_handle.clone().block_on(async move {
            let initial_cfg = config.read().await.clone();
            let initial_peers = sorted_peers(&*peers.read().await);
            let initial_icon = LandropKsniTray::build_ksni_icon(&initial_cfg);

            let tray = LandropKsniTray {
                rt_handle: rt_handle.clone(),
                config: config.clone(),
                discovery: discovery.clone(),
                ui_tx: ui_tx.clone(),
                shutdown_tx: shutdown_tx.clone(),
                snapshot_config: initial_cfg,
                snapshot_peers: initial_peers,
                snapshot_icon: initial_icon,
            };

            let handle = tray
                .assume_sni_available(true)
                .spawn()
                .await
                .map_err(|e| format!("Nie udało się zarejestrować ikony ksni w zasobniku: {e}"))?;

            info!("Ikona LanDrop zarejestrowana w zasobniku systemowym (StatusNotifierItem/ksni)");

            loop {
                tokio::select! {
                    res = ui_rx.recv() => {
                        match res {
                            Ok(()) | Err(broadcast::error::RecvError::Lagged(_)) => {
                                let new_cfg = config.read().await.clone();
                                let new_peers = sorted_peers(&*peers.read().await);
                                let new_icon = LandropKsniTray::build_ksni_icon(&new_cfg);
                                let _ = handle.update(move |t: &mut LandropKsniTray| {
                                    t.snapshot_config = new_cfg;
                                    t.snapshot_peers = new_peers;
                                    t.snapshot_icon = new_icon;
                                }).await;
                            }
                            Err(broadcast::error::RecvError::Closed) => break,
                        }
                    }
                    changed = shutdown_rx.wait_for(|v| *v) => {
                        if changed.is_ok() || changed.is_err() {
                            break;
                        }
                    }
                }
            }

            info!("Zamykanie zasobnika systemowego Linux...");
            discovery.shutdown();
            handle.shutdown().await;
            Ok(())
        })
    }
}

// =============================================================================
// macOS (Menu Bar przez tray-icon + muda + tao)
// =============================================================================
#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use muda::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
    use tao::event::Event;
    use tao::event_loop::{ControlFlow, EventLoopBuilder};
    use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
    use tray_icon::{Icon, TrayIconBuilder};

    #[derive(Debug)]
    enum TrayUserEvent {
        Menu(MenuEvent),
        Refresh,
        Quit,
    }

    enum MenuAction {
        SendTo(Peer),
        OpenFolder,
        ReloadConfig,
        Quit,
    }

    fn build_tray_icon(cfg: &Config) -> Result<Icon, String> {
        let (rgba, width, height) = load_icon_rgba(cfg);
        Icon::from_rgba(rgba, width, height)
            .map_err(|e| format!("Błąd tworzenia ikony macOS: {e}"))
    }

    fn build_menu(cfg: &Config, peer_list: &[Peer]) -> Result<(Menu, HashMap<MenuId, MenuAction>), String> {
        let menu = Menu::new();
        let mut actions = HashMap::new();

        if peer_list.is_empty() {
            let empty_item = MenuItem::new("Brak urządzeń w sieci", false, None);
            menu.append(&empty_item)
                .map_err(|e| format!("Błąd dodawania pozycji menu: {e}"))?;
        } else {
            for peer in peer_list {
                let label = format_peer_label(peer, cfg);
                let item = MenuItem::new(label, true, None);
                actions.insert(item.id().clone(), MenuAction::SendTo(peer.clone()));
                menu.append(&item)
                    .map_err(|e| format!("Błąd dodawania peera do menu: {e}"))?;
            }
        }

        menu.append(&PredefinedMenuItem::separator())
            .map_err(|e| format!("Błąd dodawania separatora: {e}"))?;

        if cfg.menu.show_open_folder {
            let open_item = MenuItem::new("Otwórz folder pobranych", true, None);
            actions.insert(open_item.id().clone(), MenuAction::OpenFolder);
            menu.append(&open_item)
                .map_err(|e| format!("Błąd dodawania pozycji folderu: {e}"))?;
        }

        let reload_item = MenuItem::new("Przeładuj config", true, None);
        actions.insert(reload_item.id().clone(), MenuAction::ReloadConfig);
        menu.append(&reload_item)
            .map_err(|e| format!("Błąd dodawania pozycji przeładowania: {e}"))?;

        let quit_item = MenuItem::new("Zakończ", true, None);
        actions.insert(quit_item.id().clone(), MenuAction::Quit);
        menu.append(&quit_item)
            .map_err(|e| format!("Błąd dodawania pozycji zakończenia: {e}"))?;

        Ok((menu, actions))
    }

    pub fn run(
        rt_handle: tokio::runtime::Handle,
        config: Arc<RwLock<Config>>,
        peers: PeerMap,
        discovery: Arc<DiscoveryHandle>,
        ui_tx: broadcast::Sender<()>,
        shutdown_tx: watch::Sender<bool>,
    ) -> Result<(), String> {
        let mut event_loop = EventLoopBuilder::<TrayUserEvent>::with_user_event().build();
        // Ukryj ikonę w Docku – czysta aplikacja paska menu macOS
        event_loop.set_activation_policy(ActivationPolicy::Accessory);

        let proxy = event_loop.create_proxy();

        let proxy_menu = proxy.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |event| {
            let _ = proxy_menu.send_event(TrayUserEvent::Menu(event));
        })));

        let mut ui_rx = ui_tx.subscribe();
        let mut shutdown_rx = shutdown_tx.subscribe();
        let proxy_bg = proxy.clone();
        rt_handle.spawn(async move {
            loop {
                tokio::select! {
                    res = ui_rx.recv() => {
                        match res {
                            Ok(()) | Err(broadcast::error::RecvError::Lagged(_)) => {
                                if proxy_bg.send_event(TrayUserEvent::Refresh).is_err() {
                                    break;
                                }
                            }
                            Err(broadcast::error::RecvError::Closed) => break,
                        }
                    }
                    _ = shutdown_rx.wait_for(|v| *v) => {
                        let _ = proxy_bg.send_event(TrayUserEvent::Quit);
                        break;
                    }
                }
            }
        });

        let initial_cfg = rt_handle.block_on(async { config.read().await.clone() });
        let initial_peers = rt_handle.block_on(async { sorted_peers(&*peers.read().await) });
        let (initial_menu, mut actions) = build_menu(&initial_cfg, &initial_peers)?;
        let initial_icon = build_tray_icon(&initial_cfg)?;

        let mut last_icon_key = (
            initial_cfg.theme.icon_path.clone(),
            initial_cfg.theme.accent.clone(),
        );

        let mut tray_icon = Some(
            TrayIconBuilder::new()
                .with_tooltip(format!("LanDrop – {}", initial_cfg.device.name))
                .with_icon(initial_icon)
                .with_menu(Box::new(initial_menu))
                .build()
                .map_err(|e| format!("Nie udało się utworzyć ikony paska menu macOS: {e}"))?,
        );

        info!("Ikona LanDrop aktywna na pasku menu macOS");

        event_loop.run(move |event, _, control_flow| {
            *control_flow = ControlFlow::Wait;

            match event {
                Event::UserEvent(TrayUserEvent::Refresh) => {
                    let cfg = rt_handle.block_on(async { config.read().await.clone() });
                    let peer_list = rt_handle.block_on(async { sorted_peers(&*peers.read().await) });

                    match build_menu(&cfg, &peer_list) {
                        Ok((new_menu, new_actions)) => {
                            actions = new_actions;
                            if let Some(ref tray) = tray_icon {
                                tray.set_menu(Some(Box::new(new_menu)));
                                let _ = tray.set_tooltip(Some(format!(
                                    "LanDrop – {}",
                                    cfg.device.name
                                )));

                                let icon_key =
                                    (cfg.theme.icon_path.clone(), cfg.theme.accent.clone());
                                if icon_key != last_icon_key
                                    && let Ok(icon) = build_tray_icon(&cfg)
                                {
                                    let _ = tray.set_icon(Some(icon));
                                    last_icon_key = icon_key;
                                }
                            }
                        }
                        Err(e) => error!("Błąd odświeżania menu macOS: {e}"),
                    }
                }
                Event::UserEvent(TrayUserEvent::Menu(menu_event)) => {
                    if let Some(action) = actions.get(menu_event.id()) {
                        match action {
                            MenuAction::SendTo(peer) => {
                                let p = peer.clone();
                                let cfg = config.clone();
                                rt_handle.spawn(async move {
                                    client::pick_and_send_file(p, cfg).await;
                                });
                            }
                            MenuAction::OpenFolder => {
                                let cfg = rt_handle.block_on(async { config.read().await.clone() });
                                open_download_folder(&cfg);
                            }
                            MenuAction::ReloadConfig => {
                                let cfg = config.clone();
                                let disc = discovery.clone();
                                let ui = ui_tx.clone();
                                rt_handle.spawn(async move {
                                    reload_config(&cfg, &disc, &ui).await;
                                });
                            }
                            MenuAction::Quit => {
                                let _ = shutdown_tx.send(true);
                                let _ = proxy.send_event(TrayUserEvent::Quit);
                            }
                        }
                    }
                }
                Event::UserEvent(TrayUserEvent::Quit) => {
                    info!("Zamykanie aplikacji LanDrop (macOS)...");
                    discovery.shutdown();
                    tray_icon.take();
                    *control_flow = ControlFlow::Exit;
                }
                _ => {}
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr};

    #[test]
    fn fallback_icon_dimensions_and_color() {
        let (rgba, w, h) = generate_fallback_icon("#3b82f6");
        assert_eq!(w, 44);
        assert_eq!(h, 44);
        assert_eq!(rgba.len(), (w * h * 4) as usize);
        assert_eq!(parse_hex_rgb("#3b82f6"), (59, 130, 246));
        assert_eq!(parse_hex_rgb("invalid"), (59, 130, 246));
    }

    #[test]
    fn formats_peer_label_with_and_without_ip() {
        let mut cfg = Config::default();
        let peer = Peer {
            fullname: "Mac-mini._landrop._tcp.local.".to_string(),
            name: "Mac-mini".to_string(),
            ip: IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10)),
            port: 8765,
            version: None,
        };
        assert_eq!(format_peer_label(&peer, &cfg), "Wyślij do: Mac-mini");
        cfg.menu.show_ip = true;
        assert_eq!(
            format_peer_label(&peer, &cfg),
            "Wyślij do: Mac-mini (192.168.1.10)"
        );
    }
}
