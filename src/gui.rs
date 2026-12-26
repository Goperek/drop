use crate::client::{self, TransferContext, format_bytes, send_notification};
use crate::discovery::{DiscoveryHandle, Peer, PeerMap, sorted_peers};
use crate::history::{TransferKind, activate_history_entry};
use crate::shortcuts::{
    GlobalShortcutController, ShortcutAction, format_egui_shortcut, parse_hotkey,
};
use crate::tray::{
    change_download_dir, open_download_folder, parse_hex_rgb, pick_default_peer, reload_config,
};
use core::num::NonZeroU32;
use egui::{Color32, CornerRadius, FontId, Frame, Margin, RichText, Stroke, Vec2};
use egui_glow::glow;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, watch};
use tracing::{error, info, warn};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::raw_window_handle::HasWindowHandle as _;
use winit::window::{Window, WindowAttributes, WindowId, WindowLevel};

#[derive(Debug)]
#[allow(dead_code)]
pub enum AppEvent {
    Redraw(Duration),
    ToggleDropZone,
    OpenDropZone(Option<String>),
    Refresh,
    ApplyShortcuts,
    HotKeyId(u32),
    Shortcut(ShortcutAction),
    Quit,
    #[cfg(target_os = "macos")]
    MacMenu(muda::MenuEvent),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveTab {
    Send,
    History,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RecordingTarget {
    OpenDropZone,
    SendClipboard,
    SendFiles,
}

struct GlutinWindowContext {
    window: Window,
    gl_context: glutin::context::PossiblyCurrentContext,
    _gl_display: glutin::display::Display,
    gl_surface: glutin::surface::Surface<glutin::surface::WindowSurface>,
}

impl GlutinWindowContext {
    fn new(
        event_loop: &ActiveEventLoop,
        always_on_top: bool,
        title: &str,
    ) -> Result<(Self, glow::Context), String> {
        use glutin::context::NotCurrentGlContext as _;
        use glutin::display::{GetGlDisplay as _, GlDisplay as _};
        use glutin::prelude::GlSurface as _;

        let mut attrs = WindowAttributes::default()
            .with_title(title)
            .with_resizable(true)
            .with_inner_size(LogicalSize::new(430.0_f64, 540.0_f64))
            .with_min_inner_size(LogicalSize::new(360.0_f64, 420.0_f64))
            .with_visible(false);

        if always_on_top {
            attrs = attrs.with_window_level(WindowLevel::AlwaysOnTop);
        }

        let config_template = glutin::config::ConfigTemplateBuilder::new()
            .prefer_hardware_accelerated(None)
            .with_depth_size(0)
            .with_stencil_size(0)
            .with_transparency(false);

        let (mut window, gl_config) = glutin_winit::DisplayBuilder::new()
            .with_preference(glutin_winit::ApiPreference::FallbackEgl)
            .with_window_attributes(Some(attrs.clone()))
            .build(event_loop, config_template, |mut configs| {
                configs
                    .next()
                    .expect("Nie znaleziono konfiguracji OpenGL dla okna Drop Zone")
            })
            .map_err(|e| format!("Błąd tworzenia kontekstu GL: {e}"))?;

        let gl_display = gl_config.display();
        let raw_window_handle = window
            .as_ref()
            .and_then(|w| w.window_handle().ok())
            .map(|h| h.as_raw());

        let context_attrs =
            glutin::context::ContextAttributesBuilder::new().build(raw_window_handle);
        let fallback_attrs = glutin::context::ContextAttributesBuilder::new()
            .with_context_api(glutin::context::ContextApi::Gles(None))
            .build(raw_window_handle);

        let not_current = unsafe {
            gl_display
                .create_context(&gl_config, &context_attrs)
                .or_else(|_| gl_display.create_context(&gl_config, &fallback_attrs))
                .map_err(|e| format!("Nie udało się utworzyć kontekstu OpenGL: {e}"))?
        };

        let window = match window.take() {
            Some(w) => w,
            None => glutin_winit::finalize_window(event_loop, attrs, &gl_config)
                .map_err(|e| format!("Błąd finalizacji okna winit: {e}"))?,
        };

        let (width, height): (u32, u32) = window.inner_size().into();
        let width = NonZeroU32::new(width).unwrap_or(NonZeroU32::MIN);
        let height = NonZeroU32::new(height).unwrap_or(NonZeroU32::MIN);

        let raw_handle = window
            .window_handle()
            .map_err(|e| format!("Brak window handle: {e}"))?
            .as_raw();

        let surface_attrs =
            glutin::surface::SurfaceAttributesBuilder::<glutin::surface::WindowSurface>::new()
                .build(raw_handle, width, height);

        let gl_surface = unsafe {
            gl_display
                .create_window_surface(&gl_config, &surface_attrs)
                .map_err(|e| format!("Błąd tworzenia powierzchni GL: {e}"))?
        };

        let gl_context = not_current
            .make_current(&gl_surface)
            .map_err(|e| format!("Błąd aktywacji kontekstu GL: {e}"))?;

        let _ = gl_surface.set_swap_interval(
            &gl_context,
            glutin::surface::SwapInterval::Wait(NonZeroU32::MIN),
        );

        let gl = unsafe {
            glow::Context::from_loader_function_cstr(|s| gl_display.get_proc_address(s))
        };

        Ok((
            Self {
                window,
                gl_context,
                _gl_display: gl_display,
                gl_surface,
            },
            gl,
        ))
    }

    fn window(&self) -> &Window {
        &self.window
    }

    fn resize(&self, size: winit::dpi::PhysicalSize<u32>) {
        use glutin::surface::GlSurface as _;
        if let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) {
            self.gl_surface.resize(&self.gl_context, w, h);
        }
    }

    fn swap_buffers(&self) -> glutin::error::Result<()> {
        use glutin::surface::GlSurface as _;
        self.gl_surface.swap_buffers(&self.gl_context)
    }
}

struct DropZoneSurface {
    gl_window: GlutinWindowContext,
    gl: Arc<glow::Context>,
    egui_glow: egui_glow::EguiGlow,
    visible: bool,
}

impl DropZoneSurface {
    fn destroy(mut self) {
        self.egui_glow.destroy();
    }
}

struct LandropApp {
    rt_handle: tokio::runtime::Handle,
    proxy: EventLoopProxy<AppEvent>,
    transfer_ctx: TransferContext,
    peers: PeerMap,
    discovery: Arc<DiscoveryHandle>,
    port_tx: watch::Sender<u16>,
    shutdown_tx: watch::Sender<bool>,

    surface: Option<DropZoneSurface>,
    repaint_delay: Duration,

    // Stan UI Drop Zone
    active_tab: ActiveTab,
    selected_peer_fullname: Option<String>,
    always_on_top: bool,
    hovered_files: Vec<PathBuf>,
    pending_dropped: Vec<PathBuf>,
    last_cursor_pos: Option<egui::Pos2>,
    peer_card_rects: Vec<(Peer, egui::Rect)>,

    // Edytor skrótów w zakładce Ustawienia
    shortcut_draft_open: String,
    shortcut_draft_clip: String,
    shortcut_draft_files: String,
    recording_target: Option<RecordingTarget>,
    shortcut_feedback: Option<(String, bool)>,

    // Globalne skróty
    shortcuts: GlobalShortcutController,

    // macOS Menu Bar
    #[cfg(target_os = "macos")]
    mac_tray: Option<tray_icon::TrayIcon>,
    #[cfg(target_os = "macos")]
    mac_actions: std::collections::HashMap<muda::MenuId, crate::tray::macos::MacMenuAction>,
    #[cfg(target_os = "macos")]
    mac_initialized: bool,
}

impl LandropApp {
    fn new(
        rt_handle: tokio::runtime::Handle,
        proxy: EventLoopProxy<AppEvent>,
        transfer_ctx: TransferContext,
        peers: PeerMap,
        discovery: Arc<DiscoveryHandle>,
        port_tx: watch::Sender<u16>,
        shutdown_tx: watch::Sender<bool>,
    ) -> Self {
        let cfg = transfer_ctx.config_snapshot();
        let mut shortcuts = GlobalShortcutController::new(|_| {});
        let _ = shortcuts.apply(&cfg.shortcuts);

        Self {
            rt_handle,
            proxy,
            transfer_ctx,
            peers,
            discovery,
            port_tx,
            shutdown_tx,
            surface: None,
            repaint_delay: Duration::MAX,
            active_tab: ActiveTab::Send,
            selected_peer_fullname: None,
            always_on_top: cfg.menu.always_on_top,
            hovered_files: Vec::new(),
            pending_dropped: Vec::new(),
            last_cursor_pos: None,
            peer_card_rects: Vec::new(),
            shortcut_draft_open: cfg.shortcuts.open_drop_zone.clone(),
            shortcut_draft_clip: cfg.shortcuts.send_clipboard.clone(),
            shortcut_draft_files: cfg.shortcuts.send_files.clone(),
            recording_target: None,
            shortcut_feedback: None,
            shortcuts,
            #[cfg(target_os = "macos")]
            mac_tray: None,
            #[cfg(target_os = "macos")]
            mac_actions: std::collections::HashMap::new(),
            #[cfg(target_os = "macos")]
            mac_initialized: false,
        }
    }

    fn sync_shortcut_drafts(&mut self) {
        let cfg = self.transfer_ctx.config_snapshot();
        self.shortcut_draft_open = cfg.shortcuts.open_drop_zone;
        self.shortcut_draft_clip = cfg.shortcuts.send_clipboard;
        self.shortcut_draft_files = cfg.shortcuts.send_files;
        self.always_on_top = cfg.menu.always_on_top;
    }

    fn ensure_window_open(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(ref mut surf) = self.surface {
            surf.visible = true;
            surf.gl_window.window().set_visible(true);
            surf.gl_window.window().set_window_level(if self.always_on_top {
                WindowLevel::AlwaysOnTop
            } else {
                WindowLevel::Normal
            });
            surf.gl_window.window().focus_window();
            surf.gl_window.window().request_redraw();
            return;
        }

        let cfg = self.transfer_ctx.config_snapshot();
        let title = format!("LanDrop – {}", cfg.device.name);
        match GlutinWindowContext::new(event_loop, self.always_on_top, &title) {
            Ok((gl_window, gl)) => {
                let gl = Arc::new(gl);
                let scale = gl_window.window().scale_factor() as f32;
                let egui_glow = egui_glow::EguiGlow::new(
                    event_loop,
                    Arc::clone(&gl),
                    None,
                    Some(scale),
                    true,
                );

                let proxy_repaint = egui::mutex::Mutex::new(self.proxy.clone());
                egui_glow
                    .egui_ctx
                    .set_request_repaint_callback(move |info| {
                        let _ = proxy_repaint.lock().send_event(AppEvent::Redraw(info.delay));
                    });

                gl_window.window().set_visible(true);
                gl_window.window().focus_window();
                gl_window.window().request_redraw();

                self.surface = Some(DropZoneSurface {
                    gl_window,
                    gl,
                    egui_glow,
                    visible: true,
                });
            }
            Err(e) => {
                error!("Nie udało się otworzyć okna Drop Zone: {e}");
            }
        }
    }

    fn hide_or_close_window(&mut self) {
        self.hovered_files.clear();
        self.pending_dropped.clear();
        self.recording_target = None;

        #[cfg(target_os = "macos")]
        {
            if let Some(ref mut surf) = self.surface {
                surf.visible = false;
                surf.gl_window.window().set_visible(false);
            }
        }

        #[cfg(not(target_os = "macos"))]
        {
            // Na Linuksie/Wayland zniszczenie powierzchni po zamknięciu uwalnia 100% zasobów GPU
            if let Some(surf) = self.surface.take() {
                surf.destroy();
            }
        }
    }

    fn toggle_drop_zone(&mut self, event_loop: &ActiveEventLoop) {
        let is_visible = self.surface.as_ref().is_some_and(|s| s.visible);
        if is_visible {
            self.hide_or_close_window();
        } else {
            self.sync_shortcut_drafts();
            self.ensure_window_open(event_loop);
        }
    }

    fn trigger_shortcut_action(&mut self, action: ShortcutAction, event_loop: &ActiveEventLoop) {
        match action {
            ShortcutAction::OpenDropZone => self.toggle_drop_zone(event_loop),
            ShortcutAction::SendClipboard => {
                if let Some(peer) = pick_default_peer(
                    &self.peers,
                    &self.transfer_ctx.history,
                    self.selected_peer_fullname.as_deref(),
                ) {
                    let ctx = self.transfer_ctx.clone();
                    self.rt_handle.spawn(async move {
                        client::send_clipboard(peer, ctx).await;
                    });
                } else {
                    self.notify_no_peers();
                }
            }
            ShortcutAction::SendFiles => {
                if let Some(peer) = pick_default_peer(
                    &self.peers,
                    &self.transfer_ctx.history,
                    self.selected_peer_fullname.as_deref(),
                ) {
                    let ctx = self.transfer_ctx.clone();
                    self.rt_handle.spawn(async move {
                        client::pick_and_send_files(peer, ctx).await;
                    });
                } else {
                    self.notify_no_peers();
                }
            }
        }
    }

    fn notify_no_peers(&self) {
        let msg = "Brak wykrytych urządzeń w sieci lokalnej".to_string();
        self.transfer_ctx.tracker.finish_err(msg.clone());
        if self.transfer_ctx.config_snapshot().device.notifications {
            std::thread::spawn(move || send_notification("LanDrop", &msg));
        }
        let _ = self.transfer_ctx.ui_tx.send(());
    }

    #[cfg(target_os = "macos")]
    fn init_macos_tray(&mut self) {
        if self.mac_initialized {
            return;
        }
        self.mac_initialized = true;

        let cfg = self.transfer_ctx.config_snapshot();
        let peer_list = sorted_peers(&self.peers);
        let hist = self.transfer_ctx.history.list();

        match (
            crate::tray::macos::build_tray_icon(&cfg),
            crate::tray::macos::build_menu(&cfg, &peer_list, &hist),
        ) {
            (Ok(icon), Ok((menu, actions))) => {
                match tray_icon::TrayIconBuilder::new()
                    .with_tooltip(format!("LanDrop – {}", cfg.device.name))
                    .with_icon(icon)
                    .with_menu(Box::new(menu))
                    .build()
                {
                    Ok(tray) => {
                        self.mac_tray = Some(tray);
                        self.mac_actions = actions;
                        info!("Ikona LanDrop aktywna na pasku menu macOS");
                    }
                    Err(e) => error!("Nie udało się utworzyć ikony paska menu macOS: {e}"),
                }
            }
            (Err(e), _) | (_, Err(e)) => {
                error!("Błąd inicjalizacji zasobnika macOS: {e}");
            }
        }
    }

    #[cfg(target_os = "macos")]
    fn refresh_macos_tray(&mut self) {
        let cfg = self.transfer_ctx.config_snapshot();
        let peer_list = sorted_peers(&self.peers);
        let hist = self.transfer_ctx.history.list();

        match crate::tray::macos::build_menu(&cfg, &peer_list, &hist) {
            Ok((new_menu, new_actions)) => {
                self.mac_actions = new_actions;
                if let Some(ref tray) = self.mac_tray {
                    tray.set_menu(Some(Box::new(new_menu)));
                    let _ = tray.set_tooltip(Some(format!("LanDrop – {}", cfg.device.name)));
                    if let Ok(icon) = crate::tray::macos::build_tray_icon(&cfg) {
                        let _ = tray.set_icon(Some(icon));
                    }
                }
            }
            Err(e) => error!("Błąd odświeżania menu macOS: {e}"),
        }
    }

    #[cfg(target_os = "macos")]
    fn handle_macos_menu_event(&mut self, event: muda::MenuEvent, event_loop: &ActiveEventLoop) {
        use crate::tray::macos::MacMenuAction;

        let Some(action) = self.mac_actions.get(event.id()) else {
            return;
        };

        match action {
            MacMenuAction::ToggleDropZone => self.toggle_drop_zone(event_loop),
            MacMenuAction::OpenDropZoneFor(fullname) => {
                self.selected_peer_fullname = Some(fullname.clone());
                self.active_tab = ActiveTab::Send;
                self.ensure_window_open(event_loop);
            }
            MacMenuAction::SendFilesTo(peer) => {
                let p = peer.clone();
                let ctx = self.transfer_ctx.clone();
                self.rt_handle.spawn(async move {
                    client::pick_and_send_files(p, ctx).await;
                });
            }
            MacMenuAction::SendFolderTo(peer) => {
                let p = peer.clone();
                let ctx = self.transfer_ctx.clone();
                self.rt_handle.spawn(async move {
                    client::pick_and_send_folder(p, ctx).await;
                });
            }
            MacMenuAction::SendClipboardTo(peer) => {
                let p = peer.clone();
                let ctx = self.transfer_ctx.clone();
                self.rt_handle.spawn(async move {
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
                self.transfer_ctx.history.clear();
                let _ = self.transfer_ctx.ui_tx.send(());
            }
            MacMenuAction::ChangeDownloadDir => {
                let cfg = self.transfer_ctx.config.clone();
                let ui = self.transfer_ctx.ui_tx.clone();
                self.rt_handle.spawn(async move {
                    change_download_dir(cfg, ui).await;
                });
            }
            MacMenuAction::ToggleAskSaveLocation => {
                crate::tray::toggle_ask_save_location(
                    &self.transfer_ctx.config,
                    &self.transfer_ctx.ui_tx,
                );
            }
            MacMenuAction::OpenFolder => {
                open_download_folder(&self.transfer_ctx.config_snapshot());
            }
            MacMenuAction::ReloadConfig => {
                let proxy = self.proxy.clone();
                reload_config(
                    &self.transfer_ctx.config,
                    &self.discovery,
                    &self.port_tx,
                    &self.transfer_ctx.ui_tx,
                    move || {
                        let _ = proxy.send_event(AppEvent::ApplyShortcuts);
                    },
                );
            }
            MacMenuAction::Quit => {
                let _ = self.shutdown_tx.send(true);
                let _ = self.proxy.send_event(AppEvent::Quit);
            }
        }
    }

    fn resolve_drop_target_peer(&self, peers: &[Peer]) -> Option<Peer> {
        if let Some(pos) = self.last_cursor_pos {
            for (peer, rect) in &self.peer_card_rects {
                if rect.contains(pos) {
                    return Some(peer.clone());
                }
            }
        }
        if let Some(ref sel) = self.selected_peer_fullname
            && let Some(p) = peers.iter().find(|p| &p.fullname == sel)
        {
            return Some(p.clone());
        }
        peers.first().cloned()
    }

    fn dispatch_pending_drops(&mut self) {
        if self.pending_dropped.is_empty() {
            return;
        }
        let paths = std::mem::take(&mut self.pending_dropped);
        self.hovered_files.clear();

        let peer_list = sorted_peers(&self.peers);
        let Some(target) = self.resolve_drop_target_peer(&peer_list) else {
            self.notify_no_peers();
            return;
        };

        self.selected_peer_fullname = Some(target.fullname.clone());
        let ctx = self.transfer_ctx.clone();
        self.rt_handle.spawn(async move {
            client::send_paths(target, paths, ctx).await;
        });
    }

    fn draw_ui(&mut self, event_loop: &ActiveEventLoop) {
        let cfg = self.transfer_ctx.config_snapshot();
        let peer_list = sorted_peers(&self.peers);
        let history_list = self.transfer_ctx.history.list();
        let status = self.transfer_ctx.tracker.snapshot();

        // Upewnij się, że wybrane urządzenie nadal istnieje lub wybierz domyślne
        if let Some(ref sel) = self.selected_peer_fullname {
            if !peer_list.iter().any(|p| &p.fullname == sel) {
                self.selected_peer_fullname = peer_list.first().map(|p| p.fullname.clone());
            }
        } else if let Some(default_p) =
            pick_default_peer(&self.peers, &self.transfer_ctx.history, None)
        {
            self.selected_peer_fullname = Some(default_p.fullname);
        }

        let (bg_r, bg_g, bg_b) = parse_hex_rgb(&cfg.theme.background);
        let (acc_r, acc_g, acc_b) = parse_hex_rgb(&cfg.theme.accent);
        let (txt_r, txt_g, txt_b) = parse_hex_rgb(&cfg.theme.text);
        let (brd_r, brd_g, brd_b) = parse_hex_rgb(&cfg.theme.border);

        let is_light = cfg.theme.mode.eq_ignore_ascii_case("light");
        let bg_color = if is_light {
            Color32::from_rgb(245, 245, 248)
        } else {
            Color32::from_rgb(bg_r, bg_g, bg_b)
        };
        let card_bg = if is_light {
            Color32::from_rgb(255, 255, 255)
        } else {
            Color32::from_rgb(
                bg_r.saturating_add(14),
                bg_g.saturating_add(14),
                bg_b.saturating_add(18),
            )
        };
        let accent_color = Color32::from_rgb(acc_r, acc_g, acc_b);
        let text_color = if is_light {
            Color32::from_rgb(24, 24, 27)
        } else {
            Color32::from_rgb(txt_r, txt_g, txt_b)
        };
        let muted_text = if is_light {
            Color32::from_rgb(100, 100, 110)
        } else {
            Color32::from_rgb(161, 161, 170)
        };
        let border_color = if is_light {
            Color32::from_rgb(218, 218, 226)
        } else {
            Color32::from_rgb(brd_r, brd_g, brd_b)
        };
        let radius = (cfg.theme.corner_radius.min(24)) as u8;
        let base_font = (cfg.theme.font_size.clamp(11, 20)) as f32;

        let mut close_window_req = false;
        let mut toggle_pin_req = false;
        let mut apply_shortcuts_req = false;
        let mut new_peer_rects: Vec<(Peer, egui::Rect)> = Vec::new();
        let hovered_files_snapshot = self.hovered_files.clone();
        let last_cursor = self.last_cursor_pos;
        let dragging_now = !hovered_files_snapshot.is_empty();

        // Oblicz, nad którą kartą peera jest kursor w czasie przeciągania
        let hovered_peer_fullname: Option<String> = if dragging_now {
            last_cursor.and_then(|pos| {
                self.peer_card_rects
                    .iter()
                    .find(|(_, r)| r.contains(pos))
                    .map(|(p, _)| p.fullname.clone())
            })
        } else {
            None
        };

        let Some(surf) = self.surface.as_mut() else {
            return;
        };

        let mut active_tab = self.active_tab;
        let mut selected_peer_fullname = self.selected_peer_fullname.clone();
        let always_on_top = self.always_on_top;
        let mut recording_target = self.recording_target;
        let mut draft_open = self.shortcut_draft_open.clone();
        let mut draft_clip = self.shortcut_draft_clip.clone();
        let mut draft_files = self.shortcut_draft_files.clone();
        let mut shortcut_feedback = self.shortcut_feedback.clone();

        let rt_handle = self.rt_handle.clone();
        let transfer_ctx = self.transfer_ctx.clone();

        surf.egui_glow.run(surf.gl_window.window(), |ui| {
            let ctx = ui.ctx().clone();

            // Zastosuj motyw z `[theme]`
            let theme = if is_light {
                egui::Theme::Light
            } else {
                egui::Theme::Dark
            };
            ctx.set_theme(theme);

            let mut visuals = if is_light {
                egui::Visuals::light()
            } else {
                egui::Visuals::dark()
            };
            visuals.panel_fill = bg_color;
            visuals.window_fill = bg_color;
            visuals.override_text_color = Some(text_color);
            visuals.selection.bg_fill = accent_color;
            visuals.widgets.inactive.bg_fill = card_bg;
            visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, border_color);
            visuals.widgets.inactive.corner_radius = CornerRadius::same(radius.min(10));
            visuals.widgets.hovered.bg_stroke = Stroke::new(1.2, accent_color);
            visuals.widgets.hovered.corner_radius = CornerRadius::same(radius.min(10));
            visuals.widgets.active.corner_radius = CornerRadius::same(radius.min(10));

            let mut style = (*ctx.style_of(theme)).clone();
            style.visuals = visuals;
            style.text_styles.insert(
                egui::TextStyle::Body,
                FontId::proportional(base_font),
            );
            style.text_styles.insert(
                egui::TextStyle::Button,
                FontId::proportional(base_font),
            );
            style.text_styles.insert(
                egui::TextStyle::Small,
                FontId::proportional((base_font - 1.5).max(10.0)),
            );
            style.text_styles.insert(
                egui::TextStyle::Heading,
                FontId::proportional(base_font + 3.5),
            );
            ctx.set_style_of(theme, style);

            // Obsługa nagrywania skrótu klawiszowego lub skrótów lokalnych okna
            // UWAGA: egui_wants_keyboard_input() musi być wywołane PRZED ctx.input(), bo ctx.input() trzyma write-lock!
            let wants_kb = ctx.egui_wants_keyboard_input();
            ctx.input(|input| {
                if let Some(target) = recording_target {
                    for ev in &input.events {
                        if let egui::Event::Key {
                            key,
                            pressed: true,
                            modifiers,
                            ..
                        } = ev
                        {
                            if *key == egui::Key::Escape {
                                recording_target = None;
                                break;
                            }
                            if let Some(combo) = format_egui_shortcut(*modifiers, *key) {
                                match target {
                                    RecordingTarget::OpenDropZone => draft_open = combo,
                                    RecordingTarget::SendClipboard => draft_clip = combo,
                                    RecordingTarget::SendFiles => draft_files = combo,
                                }
                                recording_target = None;
                                shortcut_feedback = Some((
                                    "Nagrano skrót – kliknij „Zapisz skróty”, aby zastosować."
                                        .to_string(),
                                    false,
                                ));
                                break;
                            }
                        }
                    }
                } else if !wants_kb {
                    if input.key_pressed(egui::Key::Escape) {
                        close_window_req = true;
                    }
                    // Skróty 1–9 wybierają urządzenie
                    let num_keys = [
                        egui::Key::Num1,
                        egui::Key::Num2,
                        egui::Key::Num3,
                        egui::Key::Num4,
                        egui::Key::Num5,
                        egui::Key::Num6,
                        egui::Key::Num7,
                        egui::Key::Num8,
                        egui::Key::Num9,
                    ];
                    for (idx, k) in num_keys.iter().enumerate() {
                        if input.key_pressed(*k)
                            && !input.modifiers.any()
                            && let Some(p) = peer_list.get(idx)
                        {
                            selected_peer_fullname = Some(p.fullname.clone());
                        }
                    }

                    // Cmd/Ctrl + V: wyślij schowek do wybranego urządzenia
                    if input.modifiers.command && input.key_pressed(egui::Key::V)
                        && let Some(sel) = selected_peer_fullname.as_deref()
                        && let Some(peer) = peer_list.iter().find(|p| p.fullname == sel).cloned()
                    {
                        let tctx = transfer_ctx.clone();
                        rt_handle.spawn(async move {
                            client::send_clipboard(peer, tctx).await;
                        });
                    }

                    // Cmd/Ctrl + Shift + O: wyślij folder; Cmd/Ctrl + O: wyślij pliki
                    if input.modifiers.command && input.key_pressed(egui::Key::O)
                        && let Some(sel) = selected_peer_fullname.as_deref()
                        && let Some(peer) = peer_list.iter().find(|p| p.fullname == sel).cloned()
                    {
                        let tctx = transfer_ctx.clone();
                        if input.modifiers.shift {
                            rt_handle.spawn(async move {
                                client::pick_and_send_folder(peer, tctx).await;
                            });
                        } else {
                            rt_handle.spawn(async move {
                                client::pick_and_send_files(peer, tctx).await;
                            });
                        }
                    }
                }
            });

            // Górny pasek: tytuł + zakładki + przypinanie
            egui::Panel::top("landrop_top")
                .frame(
                    Frame::new()
                        .fill(bg_color)
                        .inner_margin(Margin::symmetric(14, 10)),
                )
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("LanDrop")
                                .strong()
                                .size(base_font + 4.0)
                                .color(accent_color),
                        );
                        ui.label(
                            RichText::new(format!("• {}", cfg.device.name))
                                .small()
                                .color(muted_text),
                        );

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let pin_text = if always_on_top {
                                "📌 Przypięte"
                            } else {
                                "📌 Przypnij"
                            };
                            let pin_btn = egui::Button::new(
                                RichText::new(pin_text).small().color(if always_on_top {
                                    Color32::WHITE
                                } else {
                                    text_color
                                }),
                            )
                            .fill(if always_on_top { accent_color } else { card_bg });
                            if ui
                                .add(pin_btn)
                                .on_hover_text("Zawsze na wierzchu (wygodne przy przeciąganiu plików)")
                                .clicked()
                            {
                                toggle_pin_req = true;
                            }
                        });
                    });

                    ui.add_space(8.0);

                    ui.horizontal(|ui| {
                        let tabs = [
                            (ActiveTab::Send, "Prześlij"),
                            (ActiveTab::History, "Historia"),
                            (ActiveTab::Settings, "Ustawienia"),
                        ];
                        for (tab, label) in tabs {
                            let is_active = active_tab == tab;
                            let btn = egui::Button::new(
                                RichText::new(label).color(if is_active {
                                    Color32::WHITE
                                } else {
                                    text_color
                                }),
                            )
                            .fill(if is_active { accent_color } else { card_bg })
                            .corner_radius(CornerRadius::same(radius.min(8)));
                            if ui.add(btn).clicked() {
                                active_tab = tab;
                                recording_target = None;
                            }
                        }
                    });
                });

            // Dolny pasek statusu transferu
            egui::Panel::bottom("landrop_bottom")
                .frame(
                    Frame::new()
                        .fill(card_bg)
                        .stroke(Stroke::new(1.0, border_color))
                        .inner_margin(Margin::symmetric(14, 8)),
                )
                .show(ui, |ui| {
                    if status.active {
                        ui.label(RichText::new(&status.label).small().strong());
                        if let Some(total) = status.total_bytes
                            && total > 0
                        {
                            let frac = (status.sent_bytes as f32 / total as f32).clamp(0.0, 1.0);
                            ui.add(
                                egui::ProgressBar::new(frac)
                                    .text(format!(
                                        "{} / {} ({:.0}%)",
                                        format_bytes(status.sent_bytes),
                                        format_bytes(total),
                                        frac * 100.0
                                    ))
                                    .fill(accent_color),
                            );
                        } else {
                            ui.label(
                                RichText::new(format!(
                                    "Przesłano: {}...",
                                    format_bytes(status.sent_bytes)
                                ))
                                .small()
                                .color(muted_text),
                            );
                        }
                    } else if let Some(ref msg) = status.last_message {
                        let col = if status.last_error {
                            Color32::from_rgb(239, 68, 68)
                        } else {
                            Color32::from_rgb(34, 197, 94)
                        };
                        ui.label(RichText::new(msg).small().color(col));
                    } else {
                        ui.label(
                            RichText::new(format!(
                                "Zapis: {} • {}",
                                cfg.device.download_dir,
                                if cfg.device.ask_save_location {
                                    "pytaj przy odbiorze"
                                } else {
                                    "zapis automatyczny"
                                }
                            ))
                            .small()
                            .color(muted_text),
                        );
                    }
                });

            // Główna zawartość wybranej zakładki
            egui::CentralPanel::default()
                .frame(
                    Frame::new()
                        .fill(bg_color)
                        .inner_margin(Margin::symmetric(14, 10)),
                )
                .show(ui, |ui| match active_tab {
                    ActiveTab::Send => {
                        // Sekcja urządzeń (każda karta to także cel Drag & Drop!)
                        ui.label(
                            RichText::new("Urządzenia w sieci (kliknij lub upuść pliki na kartę)")
                                .small()
                                .color(muted_text),
                        );
                        ui.add_space(6.0);

                        if peer_list.is_empty() {
                            Frame::new()
                                .fill(card_bg)
                                .stroke(Stroke::new(1.0, border_color))
                                .corner_radius(CornerRadius::same(radius))
                                .inner_margin(Margin::same(16))
                                .show(ui, |ui| {
                                    ui.vertical_centered(|ui| {
                                        ui.label(
                                            RichText::new("Szukanie urządzeń LanDrop w LAN...")
                                                .strong(),
                                        );
                                        ui.add_space(4.0);
                                        ui.label(
                                            RichText::new(
                                                "Upewnij się, że LanDrop działa na drugim komputerze w tej samej sieci.",
                                            )
                                            .small()
                                            .color(muted_text),
                                        );
                                    });
                                });
                        } else {
                            egui::ScrollArea::vertical()
                                .max_height(190.0)
                                .show(ui, |ui| {
                                    for (idx, peer) in peer_list.iter().enumerate() {
                                        let is_selected = selected_peer_fullname.as_deref()
                                            == Some(peer.fullname.as_str());
                                        let is_drop_hovered = hovered_peer_fullname.as_deref()
                                            == Some(peer.fullname.as_str());

                                        let stroke = if is_drop_hovered {
                                            Stroke::new(2.2, Color32::from_rgb(34, 197, 94))
                                        } else if is_selected {
                                            Stroke::new(1.8, accent_color)
                                        } else {
                                            Stroke::new(1.0, border_color)
                                        };

                                        let fill = if is_drop_hovered {
                                            Color32::from_rgba_unmultiplied(34, 197, 94, 35)
                                        } else if is_selected {
                                            Color32::from_rgba_unmultiplied(
                                                acc_r, acc_g, acc_b, 30,
                                            )
                                        } else {
                                            card_bg
                                        };

                                        let frame_resp = Frame::new()
                                            .fill(fill)
                                            .stroke(stroke)
                                            .corner_radius(CornerRadius::same(radius))
                                            .inner_margin(Margin::symmetric(12, 9))
                                            .show(ui, |ui| {
                                                ui.set_width(ui.available_width());
                                                ui.horizontal(|ui| {
                                                    if idx < 9 {
                                                        ui.label(
                                                            RichText::new(format!("[{}]", idx + 1))
                                                                .small()
                                                                .color(muted_text),
                                                        );
                                                    }
                                                    ui.vertical(|ui| {
                                                        ui.label(
                                                            RichText::new(&peer.name).strong(),
                                                        );
                                                        let sub = if is_drop_hovered {
                                                            "Upuść teraz, aby wysłać tutaj!"
                                                                .to_string()
                                                        } else {
                                                            format!("{}:{}", peer.ip, peer.port)
                                                        };
                                                        ui.label(
                                                            RichText::new(sub)
                                                                .small()
                                                                .color(if is_drop_hovered {
                                                                    Color32::from_rgb(34, 197, 94)
                                                                } else {
                                                                    muted_text
                                                                }),
                                                        );
                                                    });
                                                });
                                            });

                                        let rect = frame_resp.response.rect;
                                        new_peer_rects.push((peer.clone(), rect));

                                        let interact = ui.interact(
                                            rect,
                                            ui.make_persistent_id(("peer_card", &peer.fullname)),
                                            egui::Sense::click(),
                                        );
                                        if interact.clicked() {
                                            selected_peer_fullname = Some(peer.fullname.clone());
                                        }
                                        ui.add_space(6.0);
                                    }
                                });
                        }

                        ui.add_space(8.0);

                        // Strefa upuszczania (Drop Zone)
                        let selected_peer = selected_peer_fullname
                            .as_deref()
                            .and_then(|sel| peer_list.iter().find(|p| p.fullname == sel))
                            .or_else(|| peer_list.first())
                            .cloned();

                        let drop_target_name = hovered_peer_fullname
                            .as_deref()
                            .and_then(|h| peer_list.iter().find(|p| p.fullname == h))
                            .or(selected_peer.as_ref())
                            .map(|p| p.name.as_str());

                        let drop_stroke = if dragging_now {
                            Stroke::new(2.2, accent_color)
                        } else {
                            Stroke::new(1.2, border_color)
                        };
                        let drop_fill = if dragging_now {
                            Color32::from_rgba_unmultiplied(acc_r, acc_g, acc_b, 38)
                        } else {
                            card_bg
                        };

                        Frame::new()
                            .fill(drop_fill)
                            .stroke(drop_stroke)
                            .corner_radius(CornerRadius::same(radius))
                            .inner_margin(Margin::symmetric(14, 22))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.vertical_centered(|ui| {
                                    if dragging_now {
                                        let count = hovered_files_snapshot.len();
                                        let title = match drop_target_name {
                                            Some(name) => format!(
                                                "Upuść ({count}), aby wysłać do: {name}"
                                            ),
                                            None => "Brak dostępnego urządzenia docelowego"
                                                .to_string(),
                                        };
                                        ui.label(
                                            RichText::new(title)
                                                .strong()
                                                .size(base_font + 2.0)
                                                .color(accent_color),
                                        );
                                    } else {
                                        ui.label(
                                            RichText::new("Przeciągnij i upuść pliki lub foldery")
                                                .strong()
                                                .size(base_font + 1.0),
                                        );
                                        ui.add_space(4.0);
                                        let subtitle = match drop_target_name {
                                            Some(name) => format!("Cel: {name}"),
                                            None => "Wybierz urządzenie powyżej".to_string(),
                                        };
                                        ui.label(RichText::new(subtitle).small().color(muted_text));
                                    }
                                });
                            });

                        ui.add_space(10.0);

                        // Szybkie przyciski akcji dla wybranego urządzenia
                        let has_peer = selected_peer.is_some();
                        ui.add_enabled_ui(has_peer, |ui| {
                            ui.columns(3, |cols| {
                                if cols[0]
                                    .add_sized(
                                        Vec2::new(cols[0].available_width(), 34.0),
                                        egui::Button::new("Pliki..."),
                                    )
                                    .on_hover_text("Wybierz jeden lub wiele plików (Cmd/Ctrl+O)")
                                    .clicked()
                                    && let Some(peer) = selected_peer.clone()
                                {
                                    let tctx = transfer_ctx.clone();
                                    rt_handle.spawn(async move {
                                        client::pick_and_send_files(peer, tctx).await;
                                    });
                                }

                                if cols[1]
                                    .add_sized(
                                        Vec2::new(cols[1].available_width(), 34.0),
                                        egui::Button::new("Folder..."),
                                    )
                                    .on_hover_text("Wyślij cały katalog (Cmd/Ctrl+Shift+O)")
                                    .clicked()
                                    && let Some(peer) = selected_peer.clone()
                                {
                                    let tctx = transfer_ctx.clone();
                                    rt_handle.spawn(async move {
                                        client::pick_and_send_folder(peer, tctx).await;
                                    });
                                }

                                if cols[2]
                                    .add_sized(
                                        Vec2::new(cols[2].available_width(), 34.0),
                                        egui::Button::new("Schowek"),
                                    )
                                    .on_hover_text("Wyślij tekst lub obraz ze schowka (Cmd/Ctrl+V)")
                                    .clicked()
                                    && let Some(peer) = selected_peer.clone()
                                {
                                    let tctx = transfer_ctx.clone();
                                    rt_handle.spawn(async move {
                                        client::send_clipboard(peer, tctx).await;
                                    });
                                }
                            });
                        });
                    }

                    ActiveTab::History => {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("Ostatnie transfery")
                                    .small()
                                    .color(muted_text),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if !history_list.is_empty()
                                        && ui.small_button("Wyczyść").clicked()
                                    {
                                        transfer_ctx.history.clear();
                                        let _ = transfer_ctx.ui_tx.send(());
                                    }
                                },
                            );
                        });
                        ui.add_space(6.0);

                        if history_list.is_empty() {
                            ui.label(
                                RichText::new("Brak zapisanych transferów.")
                                    .small()
                                    .color(muted_text),
                            );
                        } else {
                            egui::ScrollArea::vertical().show(ui, |ui| {
                                for entry in &history_list {
                                    Frame::new()
                                        .fill(card_bg)
                                        .stroke(Stroke::new(1.0, border_color))
                                        .corner_radius(CornerRadius::same(radius.min(10)))
                                        .inner_margin(Margin::symmetric(10, 8))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.horizontal(|ui| {
                                                ui.vertical(|ui| {
                                                    ui.label(
                                                        RichText::new(format!(
                                                            "{} {} • {}",
                                                            entry.direction_symbol(),
                                                            entry.kind_badge(),
                                                            entry.name
                                                        ))
                                                        .strong(),
                                                    );
                                                    ui.label(
                                                        RichText::new(format!(
                                                            "{} • {} • {}",
                                                            entry.formatted_time(),
                                                            format_bytes(entry.bytes),
                                                            entry.peer_name
                                                        ))
                                                        .small()
                                                        .color(muted_text),
                                                    );
                                                });

                                                ui.with_layout(
                                                    egui::Layout::right_to_left(
                                                        egui::Align::Center,
                                                    ),
                                                    |ui| {
                                                        let btn_label = match entry.kind {
                                                            TransferKind::ClipboardText
                                                            | TransferKind::ClipboardImage => {
                                                                "Kopiuj"
                                                            }
                                                            _ => "Pokaż",
                                                        };
                                                        if ui.small_button(btn_label).clicked() {
                                                            let e = entry.clone();
                                                            let tracker =
                                                                transfer_ctx.tracker.clone();
                                                            let ui_tx = transfer_ctx.ui_tx.clone();
                                                            std::thread::spawn(move || {
                                                                match activate_history_entry(&e) {
                                                                    Ok(msg) => {
                                                                        tracker.finish_ok(msg)
                                                                    }
                                                                    Err(err) => {
                                                                        tracker.finish_err(err)
                                                                    }
                                                                }
                                                                let _ = ui_tx.send(());
                                                            });
                                                        }
                                                    },
                                                );
                                            });
                                        });
                                    ui.add_space(5.0);
                                }
                            });
                        }
                    }

                    ActiveTab::Settings => {
                        egui::ScrollArea::vertical().show(ui, |ui| {
                            // Sekcja: Zapis plików
                            ui.label(RichText::new("Miejsce zapisu plików").strong());
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(&cfg.device.download_dir)
                                        .small()
                                        .color(muted_text),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.small_button("Otwórz").clicked() {
                                            open_download_folder(&cfg);
                                        }
                                        if ui.small_button("Zmień...").clicked() {
                                            let c = transfer_ctx.config.clone();
                                            let u = transfer_ctx.ui_tx.clone();
                                            rt_handle.spawn(async move {
                                                change_download_dir(c, u).await;
                                            });
                                        }
                                    },
                                );
                            });

                            ui.add_space(6.0);
                            let mut ask_save = cfg.device.ask_save_location;
                            if ui
                                .checkbox(&mut ask_save, "Pytaj gdzie zapisać po odebraniu pliku/folderu")
                                .changed()
                            {
                                if let Ok(mut g) = transfer_ctx.config.write() {
                                    g.device.ask_save_location = ask_save;
                                    let _ = g.save();
                                }
                                let _ = transfer_ctx.ui_tx.send(());
                            }

                            let mut auto_clip = cfg.device.auto_clipboard;
                            if ui
                                .checkbox(&mut auto_clip, "Automatycznie kopiuj odebrany schowek")
                                .changed()
                            {
                                if let Ok(mut g) = transfer_ctx.config.write() {
                                    g.device.auto_clipboard = auto_clip;
                                    let _ = g.save();
                                }
                                let _ = transfer_ctx.ui_tx.send(());
                            }

                            let mut notif = cfg.device.notifications;
                            if ui
                                .checkbox(&mut notif, "Powiadomienia systemowe")
                                .changed()
                            {
                                if let Ok(mut g) = transfer_ctx.config.write() {
                                    g.device.notifications = notif;
                                    let _ = g.save();
                                }
                                let _ = transfer_ctx.ui_tx.send(());
                            }

                            let mut show_ip = cfg.menu.show_ip;
                            if ui
                                .checkbox(&mut show_ip, "Pokazuj adres IP urządzeń w menu")
                                .changed()
                            {
                                if let Ok(mut g) = transfer_ctx.config.write() {
                                    g.menu.show_ip = show_ip;
                                    let _ = g.save();
                                }
                                let _ = transfer_ctx.ui_tx.send(());
                            }

                            ui.add_space(10.0);
                            ui.separator();
                            ui.add_space(8.0);

                            // Sekcja: Skróty klawiszowe
                            ui.label(RichText::new("Skróty klawiszowe").strong());
                            ui.add_space(4.0);

                            let mut shortcuts_enabled = cfg.shortcuts.enabled;
                            if ui
                                .checkbox(&mut shortcuts_enabled, "Włącz globalne skróty klawiszowe")
                                .changed()
                            {
                                if let Ok(mut g) = transfer_ctx.config.write() {
                                    g.shortcuts.enabled = shortcuts_enabled;
                                    let _ = g.save();
                                }
                                apply_shortcuts_req = true;
                                let _ = transfer_ctx.ui_tx.send(());
                            }

                            ui.add_space(4.0);
                            draw_shortcut_row(
                                ui,
                                "Otwórz Drop Zone",
                                &mut draft_open,
                                RecordingTarget::OpenDropZone,
                                &mut recording_target,
                            );
                            draw_shortcut_row(
                                ui,
                                "Wyślij schowek",
                                &mut draft_clip,
                                RecordingTarget::SendClipboard,
                                &mut recording_target,
                            );
                            draw_shortcut_row(
                                ui,
                                "Wyślij pliki",
                                &mut draft_files,
                                RecordingTarget::SendFiles,
                                &mut recording_target,
                            );

                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                if ui.button("Zapisz skróty").clicked() {
                                    // Walidacja przed zapisem
                                    let checks = [
                                        ("Otwórz Drop Zone", draft_open.trim()),
                                        ("Wyślij schowek", draft_clip.trim()),
                                        ("Wyślij pliki", draft_files.trim()),
                                    ];
                                    let mut err_msg = None;
                                    for (name, val) in checks {
                                        if !val.is_empty()
                                            && let Err(e) = parse_hotkey(val)
                                        {
                                            err_msg = Some(format!("{name}: {e}"));
                                            break;
                                        }
                                    }

                                    if let Some(e) = err_msg {
                                        shortcut_feedback = Some((e, true));
                                    } else {
                                        if let Ok(mut g) = transfer_ctx.config.write() {
                                            g.shortcuts.open_drop_zone =
                                                draft_open.trim().to_string();
                                            g.shortcuts.send_clipboard =
                                                draft_clip.trim().to_string();
                                            g.shortcuts.send_files =
                                                draft_files.trim().to_string();
                                            if let Err(e) = g.save() {
                                                shortcut_feedback =
                                                    Some((format!("Błąd zapisu: {e}"), true));
                                            } else {
                                                shortcut_feedback = Some((
                                                    "Zapisano i zaktualizowano skróty.".to_string(),
                                                    false,
                                                ));
                                                apply_shortcuts_req = true;
                                            }
                                        }
                                        let _ = transfer_ctx.ui_tx.send(());
                                    }
                                }

                                if ui.button("Przywróć domyślne").clicked() {
                                    let def = crate::config::ShortcutsConfig::default();
                                    draft_open = def.open_drop_zone;
                                    draft_clip = def.send_clipboard;
                                    draft_files = def.send_files;
                                    recording_target = None;
                                }
                            });

                            if let Some((ref msg, is_err)) = shortcut_feedback {
                                ui.add_space(4.0);
                                let col = if is_err {
                                    Color32::from_rgb(239, 68, 68)
                                } else {
                                    Color32::from_rgb(34, 197, 94)
                                };
                                ui.label(RichText::new(msg).small().color(col));
                            }

                            ui.add_space(8.0);
                            ui.label(
                                RichText::new(
                                    "Skróty w oknie: 1–9 wybór urządzenia • Cmd/Ctrl+V schowek • Cmd/Ctrl+O pliki • Cmd/Ctrl+Shift+O folder • Esc ukryj",
                                )
                                .small()
                                .color(muted_text),
                            );
                        });
                    }
                });
        });

        // Czyszczenie ekranu i malowanie egui
        unsafe {
            use glow::HasContext as _;
            surf.gl.clear_color(
                bg_color.r() as f32 / 255.0,
                bg_color.g() as f32 / 255.0,
                bg_color.b() as f32 / 255.0,
                1.0,
            );
            surf.gl.clear(glow::COLOR_BUFFER_BIT);
        }
        surf.egui_glow.paint(surf.gl_window.window());
        if let Err(e) = surf.gl_window.swap_buffers() {
            warn!("Błąd swap_buffers: {e}");
        }

        // Zapisz stan UI po klatce
        self.active_tab = active_tab;
        self.selected_peer_fullname = selected_peer_fullname;
        self.recording_target = recording_target;
        self.shortcut_draft_open = draft_open;
        self.shortcut_draft_clip = draft_clip;
        self.shortcut_draft_files = draft_files;
        self.shortcut_feedback = shortcut_feedback;
        self.peer_card_rects = new_peer_rects;

        if toggle_pin_req {
            self.always_on_top = !self.always_on_top;
            if let Some(ref surf) = self.surface {
                surf.gl_window.window().set_window_level(if self.always_on_top {
                    WindowLevel::AlwaysOnTop
                } else {
                    WindowLevel::Normal
                });
            }
            if let Ok(mut g) = self.transfer_ctx.config.write() {
                g.menu.always_on_top = self.always_on_top;
                let _ = g.save();
            }
        }

        if apply_shortcuts_req {
            let new_sc = self.transfer_ctx.config_snapshot().shortcuts;
            let warns = self.shortcuts.apply(&new_sc);
            if !warns.is_empty() {
                self.shortcut_feedback = Some((warns.join("; "), true));
            }
        }

        if close_window_req {
            self.hide_or_close_window();
        }

        // Ustawienie ControlFlow
        event_loop.set_control_flow(if self.repaint_delay.is_zero() {
            if let Some(ref s) = self.surface
                && s.visible
            {
                s.gl_window.window().request_redraw();
            }
            ControlFlow::Poll
        } else if let Some(instant) = Instant::now().checked_add(self.repaint_delay) {
            ControlFlow::WaitUntil(instant)
        } else {
            ControlFlow::Wait
        });
    }
}

fn draw_shortcut_row(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut String,
    target: RecordingTarget,
    recording: &mut Option<RecordingTarget>,
) {
    let is_recording = *recording == Some(target);
    ui.horizontal(|ui| {
        ui.label(label);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let btn_label = if is_recording {
                "Naciśnij klawisze..."
            } else {
                "Nagraj"
            };
            if ui.small_button(btn_label).clicked() {
                *recording = if is_recording { None } else { Some(target) };
            }
            ui.add(
                egui::TextEdit::singleline(value)
                    .desired_width(145.0)
                    .hint_text("np. CmdOrCtrl+Shift+D"),
            );
        });
    });
    ui.add_space(4.0);
}

impl ApplicationHandler<AppEvent> for LandropApp {
    fn resumed(&mut self, _event_loop: &ActiveEventLoop) {
        #[cfg(target_os = "macos")]
        self.init_macos_tray();
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: AppEvent) {
        match event {
            AppEvent::Redraw(delay) => {
                self.repaint_delay = delay;
                if delay.is_zero()
                    && let Some(ref surf) = self.surface
                    && surf.visible
                {
                    surf.gl_window.window().request_redraw();
                }
            }
            AppEvent::ToggleDropZone => self.toggle_drop_zone(event_loop),
            AppEvent::OpenDropZone(peer_fullname) => {
                if let Some(full) = peer_fullname {
                    self.selected_peer_fullname = Some(full);
                }
                self.active_tab = ActiveTab::Send;
                self.sync_shortcut_drafts();
                self.ensure_window_open(event_loop);
            }
            AppEvent::Refresh => {
                #[cfg(target_os = "macos")]
                self.refresh_macos_tray();

                if let Some(ref surf) = self.surface
                    && surf.visible
                {
                    surf.gl_window.window().request_redraw();
                }
            }
            AppEvent::ApplyShortcuts => {
                let sc = self.transfer_ctx.config_snapshot().shortcuts;
                self.sync_shortcut_drafts();
                let _ = self.shortcuts.apply(&sc);
                #[cfg(target_os = "macos")]
                self.refresh_macos_tray();
            }
            AppEvent::HotKeyId(id) => {
                if let Some(action) = self.shortcuts.resolve_id(id) {
                    info!("Wyzwolono globalny skrót klawiszowy: {:?}", action);
                    self.trigger_shortcut_action(action, event_loop);
                }
            }
            AppEvent::Shortcut(action) => {
                self.trigger_shortcut_action(action, event_loop);
            }
            #[cfg(target_os = "macos")]
            AppEvent::MacMenu(menu_event) => {
                self.handle_macos_menu_event(menu_event, event_loop);
            }
            AppEvent::Quit => {
                info!("Zamykanie pętli GUI LanDrop...");
                if let Some(surf) = self.surface.take() {
                    surf.destroy();
                }
                #[cfg(target_os = "macos")]
                {
                    self.mac_tray.take();
                }
                event_loop.exit();
            }
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        match &event {
            WindowEvent::CloseRequested => {
                self.hide_or_close_window();
                return;
            }
            WindowEvent::Resized(physical_size) => {
                if let Some(ref surf) = self.surface {
                    surf.gl_window.resize(*physical_size);
                    surf.gl_window.window().request_redraw();
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                if let Some(ref surf) = self.surface {
                    let scale = surf.gl_window.window().scale_factor() as f32;
                    self.last_cursor_pos = Some(egui::Pos2::new(
                        position.x as f32 / scale,
                        position.y as f32 / scale,
                    ));
                }
            }
            WindowEvent::HoveredFile(path) => {
                if !self.hovered_files.contains(path) {
                    self.hovered_files.push(path.clone());
                }
                if let Some(ref surf) = self.surface {
                    surf.gl_window.window().request_redraw();
                }
            }
            WindowEvent::HoveredFileCancelled => {
                self.hovered_files.clear();
                if let Some(ref surf) = self.surface {
                    surf.gl_window.window().request_redraw();
                }
            }
            WindowEvent::DroppedFile(path) => {
                self.pending_dropped.push(path.clone());
                if let Some(ref surf) = self.surface {
                    surf.gl_window.window().request_redraw();
                }
            }
            WindowEvent::RedrawRequested => {
                self.draw_ui(event_loop);
                return;
            }
            _ => {}
        }

        if let Some(ref mut surf) = self.surface {
            let response = surf
                .egui_glow
                .on_window_event(surf.gl_window.window(), &event);
            if response.repaint {
                surf.gl_window.window().request_redraw();
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        // Zgrupuj wszystkie pliki/foldery upuszczone w tej samej akcji Drag & Drop w jeden transfer!
        if !self.pending_dropped.is_empty() {
            self.dispatch_pending_drops();
            if let Some(ref surf) = self.surface
                && surf.visible
            {
                surf.gl_window.window().request_redraw();
            }
        }

        if let Some(ref surf) = self.surface
            && surf.visible
            && self.repaint_delay.is_zero()
        {
            surf.gl_window.window().request_redraw();
            event_loop.set_control_flow(ControlFlow::Poll);
        }
    }
}

/// Uruchamia główną pętlę `winit` (zarządza oknem Drop Zone, globalnymi skrótami i zasobnikiem).
pub fn run_app(
    rt_handle: tokio::runtime::Handle,
    transfer_ctx: TransferContext,
    peers: PeerMap,
    discovery: Arc<DiscoveryHandle>,
    port_tx: watch::Sender<u16>,
    shutdown_tx: watch::Sender<bool>,
) -> Result<(), String> {
    let mut builder = EventLoop::<AppEvent>::with_user_event();

    #[cfg(target_os = "macos")]
    {
        use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
        // Czysta aplikacja paska menu – brak ikony w Docku
        builder
            .with_activation_policy(ActivationPolicy::Accessory)
            .with_default_menu(false);
    }

    let event_loop = builder
        .build()
        .map_err(|e| format!("Nie udało się utworzyć pętli zdarzeń winit: {e}"))?;
    let proxy = event_loop.create_proxy();

    // Przekazywanie zdarzeń globalnych skrótów (`global-hotkey`)
    let proxy_hk = proxy.clone();
    GlobalShortcutController::install_event_forwarder(move |id| {
        let _ = proxy_hk.send_event(AppEvent::HotKeyId(id));
    });

    // Na macOS: przekazywanie zdarzeń menu zasobnika (`muda`)
    #[cfg(target_os = "macos")]
    {
        let proxy_menu = proxy.clone();
        muda::MenuEvent::set_event_handler(Some(Arc::new(move |ev| {
            let _ = proxy_menu.send_event(AppEvent::MacMenu(ev));
        })));
    }

    // Na Linuksie: zasobnik systemowy `ksni` (StatusNotifierItem po D-Bus)
    #[cfg(target_os = "linux")]
    {
        crate::tray::linux::spawn_linux_tray(
            rt_handle.clone(),
            transfer_ctx.clone(),
            peers.clone(),
            discovery.clone(),
            port_tx.clone(),
            shutdown_tx.clone(),
            proxy.clone(),
        );

        // Na Wayland (KDE Plasma): XDG GlobalShortcuts Portal
        let proxy_portal = proxy.clone();
        crate::shortcuts::spawn_wayland_portal_shortcuts(
            &rt_handle,
            transfer_ctx.config_snapshot().shortcuts,
            move |action| {
                let _ = proxy_portal.send_event(AppEvent::Shortcut(action));
            },
        );
    }

    // Gniazdo sterujące IPC (dla `landrop toggle`, `landrop send-clipboard`, `landrop send-files`)
    #[cfg(unix)]
    {
        let proxy_ipc = proxy.clone();
        crate::shortcuts::spawn_ipc_listener(&rt_handle, shutdown_tx.subscribe(), move |action| {
            let _ = proxy_ipc.send_event(AppEvent::Shortcut(action));
        });
    }

    // Przekazywanie zdarzeń odświeżenia UI i zamknięcia do pętli winit
    let mut ui_rx = transfer_ctx.ui_tx.subscribe();
    let mut shutdown_rx = shutdown_tx.subscribe();
    let proxy_bg = proxy.clone();
    rt_handle.spawn(async move {
        loop {
            tokio::select! {
                res = ui_rx.recv() => {
                    match res {
                        Ok(()) | Err(broadcast::error::RecvError::Lagged(_)) => {
                            if proxy_bg.send_event(AppEvent::Refresh).is_err() {
                                break;
                            }
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
                _ = shutdown_rx.wait_for(|v| *v) => {
                    let _ = proxy_bg.send_event(AppEvent::Quit);
                    break;
                }
            }
        }
    });

    let mut app = LandropApp::new(
        rt_handle,
        proxy,
        transfer_ctx,
        peers,
        discovery,
        port_tx,
        shutdown_tx,
    );

    event_loop
        .run_app(&mut app)
        .map_err(|e| format!("Błąd pętli zdarzeń GUI: {e}"))
}
