use std::collections::VecDeque;
use std::net::{IpAddr, SocketAddr};
use std::num::{NonZeroU16, NonZeroUsize};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use bytes::Bytes;
use ironrdp_displaycontrol::pdu::DisplayControlMonitorLayout;
use ironrdp_egfx::server::FrameSubmissionError;
use ironrdp_pdu::geometry::InclusiveRectangle;
use ironrdp_server::{
    BitmapUpdate, ConnectionHandler, ConnectionInfo, ConnectionPolicy, Credentials, DesktopSize,
    DisplayContext, DisplayUpdate, GfxServerHandle, KeyboardEvent, MouseButton, MouseEvent,
    NStatusCode, PixelFormat, PostConnectionAction, RdpServer, RdpServerDisplay,
    RdpServerDisplayUpdates, RdpServerHandle, RdpServerInputHandler, ServerError,
    ServerErrorExt as _, ServerResult,
};
use rdps_common::{CanvasMode, InputBackendPolicy, RdpsConfig, SingleClientPolicy};
use rdps_gfx::{
    FrameDecision, GopBackpressureGate, ViewportLayout, compute_surfaceflinger_projection,
    fit_aligned_canvas,
};
use rdps_input::{
    ANDROID_KEYCODE_BACK, InterceptedShortcut, ModifierState, PressedKeyTracker, ScancodeKey,
    ShortcutBindings, UinputDevice, map_client_pointer, scancode_to_android_keycode,
};
use rdps_video::{
    AvcFramePacket, DisplayInfoSnapshot, InputCommand, InputCommandSender, SessionBridge,
    SessionEvent, SessionSourceConfig,
};
use tokio::sync::{mpsc, watch};

use crate::audio::{AndroidSoundFactory, AudioFormatSpec, AudioHub};
use crate::clipboard::{AndroidCliprdrFactory, ClipboardHub};
use crate::egfx::{
    AndroidGfxFactory, EgfxSignalHub, EgfxSurfaceTopology, configure_egfx_viewport_surface,
    submit_egfx_avc420_au,
};
use crate::guard::{ConnectionGuard, DEFAULT_HANDSHAKE_CONCURRENCY};
use crate::tls::ServerTlsIdentity;

const DEFAULT_MAX_FRAMES_IN_FLIGHT: u32 = 10;
const LAYOUT_RESIZE_DEBOUNCE: Duration = Duration::from_millis(280);

const ANDROID_META_SHIFT_ON: i32 = 0x01;
const ANDROID_META_ALT_ON: i32 = 0x02;
const ANDROID_META_CTRL_ON: i32 = 0x1000;

const ANDROID_BUTTON_PRIMARY: i32 = 1;
const ANDROID_BUTTON_SECONDARY: i32 = 2;
const ANDROID_BUTTON_TERTIARY: i32 = 4;
const ANDROID_BUTTON_FORWARD: i32 = 16;

/// Handle allowing zero-downtime hot-reload (`SIGHUP` / `--reload`) of credentials and
/// customizable "三大金刚" / rotation shortcut bindings while `RdpServer` is running.
#[derive(Clone)]
pub struct LiveReloadHandle {
    server_handle: RdpServerHandle,
    shared: Arc<Mutex<ActiveSessionState>>,
    cursor_tx: Arc<watch::Sender<(bool, bool)>>,
    screen_off_tx: Arc<watch::Sender<bool>>,
    audio_tx: Arc<watch::Sender<bool>>,
    bitrate_tx: Arc<watch::Sender<u32>>,
}

impl LiveReloadHandle {
    pub fn reload_from_config(&self, cfg: &RdpsConfig) -> Result<()> {
        cfg.validate()?;
        let shortcuts = parse_shortcuts_from_config(cfg)?;
        let cfg_fps = if cfg.fps == 0 {
            0
        } else {
            cfg.fps.clamp(1, 120)
        };
        let cfg_bitrate = if cfg.bitrate_kbps == 0 {
            0
        } else {
            cfg.bitrate_kbps.clamp(200, 100_000)
        };
        {
            let mut st = self.shared.lock().unwrap();
            st.shortcuts = shortcuts;
            st.android_cursor = cfg.android_cursor;
            st.client_cursor = cfg.client_cursor;
            st.mouse_back_button = cfg.mouse_back_button;
            st.turn_screen_off = cfg.turn_screen_off;
            st.audio_enabled = cfg.audio_enabled;
            st.input_backend = cfg.input_backend;
            st.canvas_mode = cfg.canvas_mode;
            st.fps = cfg_fps;
            st.bitrate_kbps = cfg_bitrate;
            st.max_long_edge = cfg.max_long_edge.clamp(256, 4096);
            st.keyframe_interval_s = cfg.keyframe_interval_s.clamp(1, 60);
            st.allow_software_encoder = cfg.allow_software_encoder;
        }
        let _ = self.cursor_tx.send((cfg.android_cursor, cfg.client_cursor));
        let _ = self.screen_off_tx.send(cfg.turn_screen_off);
        let _ = self.audio_tx.send(cfg.audio_enabled);
        let _ = self.bitrate_tx.send(cfg_bitrate);

        if cfg.is_credentials_configured() {
            let strict_domain = cfg
                .strict_domain
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);
            self.server_handle
                .set_credentials(Credentials {
                    username: cfg.username.trim().to_string(),
                    password: format!("$NTLM$:{}", cfg.nt_hash.trim()),
                    domain: strict_domain,
                })
                .map_err(|e| anyhow::anyhow!("failed to queue live credential update: {e}"))?;
        }
        Ok(())
    }
}

pub fn parse_shortcuts_from_config(cfg: &RdpsConfig) -> Result<ShortcutBindings> {
    ShortcutBindings::from_specs(
        &cfg.shortcut_back,
        &cfg.shortcut_home,
        &cfg.shortcut_recents,
        &cfg.rotation_shortcut,
    )
    .map_err(|e| anyhow::anyhow!(e))
}

/// Builds a configured, NLA-enforced (`Hybrid` TLS + CredSSP/NTLMv2) `RdpServer` with
/// zero-copy `RDPGFX AVC420` hardware H.264 video pipeline enabled.
pub fn build_rdp_server(
    bind_addr: SocketAddr,
    cfg: &RdpsConfig,
    tls: ServerTlsIdentity,
    source: SessionSourceConfig,
) -> Result<(RdpServer, LiveReloadHandle)> {
    if !cfg.is_credentials_configured() {
        bail!("refusing to build RDP server without configured username and nt_hash");
    }

    let shortcuts = parse_shortcuts_from_config(cfg)?;
    let cfg_fps = if cfg.fps == 0 {
        0
    } else {
        cfg.fps.clamp(1, 120)
    };
    let cfg_bitrate = if cfg.bitrate_kbps == 0 {
        0
    } else {
        cfg.bitrate_kbps.clamp(200, 100_000)
    };
    let (cursor_tx, _) = watch::channel((cfg.android_cursor, cfg.client_cursor));
    let cursor_tx = Arc::new(cursor_tx);
    let (screen_off_tx, _) = watch::channel(cfg.turn_screen_off);
    let screen_off_tx = Arc::new(screen_off_tx);
    let (audio_tx, _) = watch::channel(cfg.audio_enabled);
    let audio_tx = Arc::new(audio_tx);
    let (bitrate_tx, _) = watch::channel(cfg_bitrate);
    let bitrate_tx = Arc::new(bitrate_tx);
    let (layout_tx, _) = watch::channel::<Option<DesktopSize>>(None);
    let (redraw_tx, _) = watch::channel::<u64>(0);
    let shared = Arc::new(Mutex::new(ActiveSessionState {
        shortcuts,
        android_cursor: cfg.android_cursor,
        client_cursor: cfg.client_cursor,
        mouse_back_button: cfg.mouse_back_button,
        turn_screen_off: cfg.turn_screen_off,
        audio_enabled: cfg.audio_enabled,
        input_backend: cfg.input_backend,
        canvas_mode: cfg.canvas_mode,
        fps: cfg_fps,
        bitrate_kbps: cfg_bitrate,
        max_long_edge: cfg.max_long_edge.clamp(256, 4096),
        keyframe_interval_s: cfg.keyframe_interval_s.clamp(1, 60),
        allow_software_encoder: cfg.allow_software_encoder,
        ..ActiveSessionState::default()
    }));
    let guard = ConnectionGuard::new(cfg.allowed_cidrs.clone(), DEFAULT_HANDSHAKE_CONCURRENCY);
    let policy = match cfg.single_client_policy {
        SingleClientPolicy::Preempt => ConnectionPolicy::Preempt,
        SingleClientPolicy::Reject => ConnectionPolicy::Reject,
    };

    let egfx_hub = EgfxSignalHub::new();
    let clipboard_hub = ClipboardHub::new();
    let audio_hub = AudioHub::new();

    // Determine initial server-offered desktop size & client-size policy:
    // - `CanvasMode::Device`: `honor_client_desktop_size = None` so `DemandActivePdu` immediately
    //   sizes `mstsc.exe`'s outer window, `IHWindowClass`, and `OPWindowClass` tightly to the
    //   phone's portrait aspect ratio (e.g. `576x1280`, fitting cleanly inside a 1440p desktop
    //   above the Windows taskbar with zero scrollbars and zero Smart-Sizing blur).
    // - `CanvasMode::Client`: clamp `honor_client_desktop_size` to `1920x1072` (`8040 <= 8192`
    //   H.264 Level 4.1 macroblocks, 16px-aligned 16:9) so `DemandActivePdu == ResetGraphics ==
    //   CreateSurface` holds from frame 0 on both hardware and emulator encoders.
    let initial_device_size = match &source {
        SessionSourceConfig::Mock {
            logical_width,
            logical_height,
            ..
        } => compute_initial_device_desktop(*logical_width, *logical_height, cfg.max_long_edge),
        SessionSourceConfig::AndroidHelper { .. } => {
            // Query Display 0 dimensions if running on Android; fallback to 1080x2400 -> 576x1280.
            compute_initial_device_desktop(1080, 2400, cfg.max_long_edge)
        }
    };

    let (initial_desktop_size, honor_client_size) = match cfg.canvas_mode {
        CanvasMode::Device => (initial_device_size, None),
        CanvasMode::Client => {
            let max_w = (cfg.max_long_edge.clamp(256, 4096) / 16 * 16).min(1920) as u16;
            let max_h = ((max_w as u32 * 9 / 16) / 16 * 16).clamp(256, 1072) as u16;
            (
                DesktopSize {
                    width: 1280.min(max_w),
                    height: 720.min(max_h),
                },
                Some(DesktopSize {
                    width: max_w,
                    height: max_h,
                }),
            )
        }
    };

    let mut server = RdpServer::builder()
        .with_addr(bind_addr)
        .with_hybrid(tls.acceptor, tls.pub_key)
        .with_input_handler(AndroidRdpInput {
            shared: shared.clone(),
        })
        .with_display_handler(AndroidRdpDisplay {
            shared: shared.clone(),
            source,
            egfx_hub: egfx_hub.clone(),
            clipboard_hub: clipboard_hub.clone(),
            audio_hub: audio_hub.clone(),
            cursor_tx: cursor_tx.clone(),
            screen_off_tx: screen_off_tx.clone(),
            audio_tx: audio_tx.clone(),
            bitrate_tx: bitrate_tx.clone(),
            layout_tx: Arc::new(layout_tx),
            redraw_tx: Arc::new(redraw_tx),
            client_max_bounds: DesktopSize {
                width: 1920,
                height: 1280,
            },
            desktop_size: initial_desktop_size,
            prepared_bridge: None,
        })
        .with_cliprdr_factory(Some(Box::new(AndroidCliprdrFactory::new(clipboard_hub))))
        .with_sound_factory(Some(Box::new(AndroidSoundFactory::new(audio_hub))))
        .with_gfx_factory(Some(Box::new(AndroidGfxFactory::new(
            egfx_hub.clone(),
            DEFAULT_MAX_FRAMES_IN_FLIGHT,
        ))))
        // Keep `egfx_core_frame_ack_limit` disabled (`false`): `TS_FRAME_ACKNOWLEDGE_CAPABILITYSET`
        // is defined for legacy `SurfaceCommands` (`mstsc.exe` sends `1`), whereas `MS-RDPEGFX`
        // runs its own `RDPGFX_FRAME_ACKNOWLEDGE_PDU` queue depth (`DEFAULT_MAX_FRAMES_IN_FLIGHT`).
        .with_egfx_core_frame_ack_limit(false)
        .with_connection_policy(policy)
        .with_honor_client_desktop_size(honor_client_size)
        .with_connection_handler(Some(Box::new(GuardConnectionHandler {
            guard,
            last_peer_ip: None,
        })))
        .build();

    egfx_hub.set_event_sender(server.event_sender().clone());

    let strict_domain = cfg
        .strict_domain
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    server.set_credentials(Some(Credentials {
        username: cfg.username.trim().to_string(),
        password: format!("$NTLM$:{}", cfg.nt_hash.trim()),
        domain: strict_domain,
    }));

    let reload_handle = LiveReloadHandle {
        server_handle: server.handle().clone(),
        shared,
        cursor_tx,
        screen_off_tx,
        audio_tx,
        bitrate_tx,
    };

    Ok((server, reload_handle))
}

struct ActiveSessionState {
    shortcuts: ShortcutBindings,
    android_cursor: bool,
    client_cursor: bool,
    mouse_back_button: bool,
    turn_screen_off: bool,
    audio_enabled: bool,
    input_backend: InputBackendPolicy,
    canvas_mode: CanvasMode,
    fps: u32,
    bitrate_kbps: u32,
    max_long_edge: u32,
    keyframe_interval_s: u32,
    allow_software_encoder: bool,
    viewport: Option<ViewportLayout>,
    display_info: Option<DisplayInfoSnapshot>,
    input_tx: Option<InputCommandSender>,
    uinput: Option<UinputDevice>,
    pressed_keys: PressedKeyTracker,
    mouse_x: u16,
    mouse_y: u16,
    mouse_buttons: i32,
    lctrl: bool,
    rctrl: bool,
    lalt: bool,
    ralt: bool,
    lshift: bool,
    rshift: bool,
    lwin: bool,
    rwin: bool,
}

impl Default for ActiveSessionState {
    fn default() -> Self {
        Self {
            shortcuts: ShortcutBindings::default(),
            android_cursor: true,
            client_cursor: true,
            mouse_back_button: true,
            turn_screen_off: false,
            audio_enabled: true,
            input_backend: InputBackendPolicy::Auto,
            canvas_mode: CanvasMode::Client,
            fps: 30,
            bitrate_kbps: 8000,
            max_long_edge: 1920,
            keyframe_interval_s: 2,
            allow_software_encoder: false,
            viewport: None,
            display_info: None,
            input_tx: None,
            uinput: None,
            pressed_keys: PressedKeyTracker::new(),
            mouse_x: 0,
            mouse_y: 0,
            mouse_buttons: 0,
            lctrl: false,
            rctrl: false,
            lalt: false,
            ralt: false,
            lshift: false,
            rshift: false,
            lwin: false,
            rwin: false,
        }
    }
}

impl ActiveSessionState {
    fn is_ctrl_held(&self) -> bool {
        self.lctrl || self.rctrl
    }

    fn is_alt_held(&self) -> bool {
        self.lalt || self.ralt
    }

    fn is_shift_held(&self) -> bool {
        self.lshift || self.rshift
    }

    fn is_win_held(&self) -> bool {
        self.lwin || self.rwin
    }

    fn modifier_state(&self) -> ModifierState {
        ModifierState {
            ctrl: self.is_ctrl_held(),
            alt: self.is_alt_held(),
            shift: self.is_shift_held(),
            win: self.is_win_held(),
        }
    }

    fn meta_state(&self) -> i32 {
        let mut meta = 0;
        if self.is_shift_held() {
            meta |= ANDROID_META_SHIFT_ON;
        }
        if self.is_alt_held() {
            meta |= ANDROID_META_ALT_ON;
        }
        if self.is_ctrl_held() {
            meta |= ANDROID_META_CTRL_ON;
        }
        meta
    }

    fn update_modifier(&mut self, code: u8, extended: bool, down: bool) {
        match (code, extended) {
            (0x1D, false) => self.lctrl = down,
            (0x1D, true) => self.rctrl = down,
            (0x38, false) => self.lalt = down,
            (0x38, true) => self.ralt = down,
            (0x2A, false) => self.lshift = down,
            (0x36, false) => self.rshift = down,
            (0x5B, true) => self.lwin = down,
            (0x5C, true) => self.rwin = down,
            _ => {}
        }
    }

    fn flush_held_keys(&mut self) {
        if let Some(tx) = &self.input_tx {
            for key in self.pressed_keys.drain_for_release() {
                if let Some(keycode) = scancode_to_android_keycode(key.code, key.extended) {
                    tx.send(InputCommand::Key {
                        keycode,
                        down: false,
                        meta: 0,
                    });
                }
            }
        } else {
            let _ = self.pressed_keys.drain_for_release();
        }
        self.lctrl = false;
        self.rctrl = false;
        self.lalt = false;
        self.ralt = false;
        self.lshift = false;
        self.rshift = false;
        self.lwin = false;
        self.rwin = false;
    }

    fn clear_session(&mut self) {
        self.flush_held_keys();
        self.mouse_buttons = 0;
        self.viewport = None;
        self.display_info = None;
        self.input_tx = None;
        self.uinput = None;
    }
}

struct GuardConnectionHandler {
    guard: ConnectionGuard,
    last_peer_ip: Option<IpAddr>,
}

impl ConnectionHandler for GuardConnectionHandler {
    fn on_accept(&mut self, peer: SocketAddr) -> bool {
        if !self.guard.is_ip_allowed(peer.ip()) {
            tracing::warn!(%peer, "rejected TCP connection outside allowed_cidrs");
            return false;
        }
        self.last_peer_ip = Some(peer.ip());
        true
    }

    fn logon_refusal(&mut self, peer: SocketAddr) -> Option<NStatusCode> {
        self.last_peer_ip = Some(peer.ip());
        if let Some(rem_secs) = self.guard.remaining_lockout_secs(peer.ip(), Instant::now()) {
            tracing::warn!(
                %peer,
                retry_after_secs = rem_secs,
                "refusing NLA logon with ACCOUNT_LOCKED_OUT due to failed-auth backoff"
            );
            return Some(NStatusCode::ACCOUNT_LOCKED_OUT);
        }
        None
    }

    fn on_authenticated(&mut self, success: bool, reason: Option<&str>) {
        if let Some(ip) = self.last_peer_ip {
            if success {
                self.guard.record_auth_success(ip);
                tracing::info!(peer_ip = %ip, "CredSSP/NLA authentication succeeded");
            } else {
                self.guard.record_auth_failure(ip, Instant::now());
                tracing::warn!(
                    peer_ip = %ip,
                    reason = reason.unwrap_or("unknown"),
                    "CredSSP/NLA authentication failed"
                );
            }
        }
    }

    fn on_connection_info(&mut self, info: &ConnectionInfo) {
        tracing::info!(
            peer = ?info.peer_addr,
            client_name = %info.client_name,
            client_build = info.client_build,
            auto_reconnect = info.auto_reconnect,
            "RDP session activated"
        );
    }

    fn on_disconnected(
        &mut self,
        peer: SocketAddr,
        duration: Duration,
        error: Option<&ServerError>,
    ) -> PostConnectionAction {
        tracing::info!(
            %peer,
            duration_ms = duration.as_millis(),
            error = ?error.map(ToString::to_string),
            "RDP session disconnected"
        );
        PostConnectionAction::Continue
    }
}

struct AndroidRdpDisplay {
    shared: Arc<Mutex<ActiveSessionState>>,
    source: SessionSourceConfig,
    egfx_hub: EgfxSignalHub,
    clipboard_hub: ClipboardHub,
    audio_hub: AudioHub,
    cursor_tx: Arc<watch::Sender<(bool, bool)>>,
    screen_off_tx: Arc<watch::Sender<bool>>,
    audio_tx: Arc<watch::Sender<bool>>,
    bitrate_tx: Arc<watch::Sender<u32>>,
    layout_tx: Arc<watch::Sender<Option<DesktopSize>>>,
    redraw_tx: Arc<watch::Sender<u64>>,
    client_max_bounds: DesktopSize,
    desktop_size: DesktopSize,
    prepared_bridge: Option<SessionBridge>,
}

#[async_trait::async_trait]
impl RdpServerDisplay for AndroidRdpDisplay {
    async fn size(&mut self) -> DesktopSize {
        self.desktop_size
    }

    async fn request_initial_size(&mut self, client_size: DesktopSize) -> DesktopSize {
        let clamped_client = DesktopSize {
            width: client_size.width.clamp(256, 4096),
            height: client_size.height.clamp(256, 4096),
        };
        self.client_max_bounds = clamped_client;

        let (canvas_mode, max_long_edge) = {
            let st = self.shared.lock().unwrap();
            (st.canvas_mode, st.max_long_edge)
        };

        let adopted = match canvas_mode {
            CanvasMode::Client => {
                self.prepared_bridge = None;
                let (aw, ah) = fit_aligned_canvas(
                    clamped_client.width as u32,
                    clamped_client.height as u32,
                    max_long_edge.min(1920),
                    8192,
                    16,
                    16,
                );
                DesktopSize {
                    width: aw as u16,
                    height: ah as u16,
                }
            }
            CanvasMode::Device => {
                // `request_initial_size` executes strictly post-NLA. Query Display 0's live
                // orientation & alignment and compute the tight device desktop size.
                match SessionBridge::start(&self.source).await {
                    Ok(bridge) => {
                        let target = compute_device_desktop_for_client(
                            clamped_client,
                            bridge.initial_display,
                            max_long_edge,
                        );
                        self.prepared_bridge = Some(bridge);
                        target
                    }
                    Err(err) => {
                        tracing::warn!(
                            %err,
                            "pre-sizing session bridge failed; keeping initial device desktop size"
                        );
                        self.prepared_bridge = None;
                        self.desktop_size
                    }
                }
            }
        };

        tracing::info!(
            ?canvas_mode,
            requested_w = client_size.width,
            requested_h = client_size.height,
            adopted_w = adopted.width,
            adopted_h = adopted.height,
            "negotiated RDP desktop canvas size"
        );
        self.desktop_size = adopted;
        adopted
    }

    async fn offers_display_control(&mut self) -> bool {
        // Required by MS-RDPEDISP 1.3 / MS-RDPEGFX 3.3.5.14 so Windows `mstsc.exe` accepts
        // `ResetGraphics` dimensions differing from `DemandActive` and sends dynamic window
        // layout updates (`request_layout`) when the user resizes the client window.
        true
    }

    fn request_layout(&mut self, layout: DisplayControlMonitorLayout) {
        let (raw_w, raw_h) = layout.desktop_size();
        if raw_w == 0 || raw_h == 0 {
            return;
        }
        let requested = DesktopSize {
            width: (raw_w as u16).clamp(256, 4096),
            height: (raw_h as u16).clamp(256, 4096),
        };
        self.client_max_bounds = requested;
        let canvas_mode = self.shared.lock().unwrap().canvas_mode;
        if canvas_mode == CanvasMode::Client {
            let _ = self.layout_tx.send(Some(requested));
        }
    }

    fn request_redraw(&mut self, _area: InclusiveRectangle) {
        let next = self.redraw_tx.borrow().wrapping_add(1);
        let _ = self.redraw_tx.send(next);
    }

    async fn updates(
        &mut self,
        ctx: DisplayContext,
    ) -> ServerResult<Box<dyn RdpServerDisplayUpdates>> {
        let _ = self.layout_tx.send(None);
        let mut layout_rx = self.layout_tx.subscribe();
        let _ = layout_rx.borrow_and_update();
        let mut redraw_rx = self.redraw_tx.subscribe();
        let _ = redraw_rx.borrow_and_update();
        let mut cursor_rx = self.cursor_tx.subscribe();
        let _ = cursor_rx.borrow_and_update();
        let mut screen_off_rx = self.screen_off_tx.subscribe();
        let _ = screen_off_rx.borrow_and_update();
        let mut audio_rx = self.audio_tx.subscribe();
        let _ = audio_rx.borrow_and_update();
        let mut bitrate_rx = self.bitrate_tx.subscribe();
        let _ = bitrate_rx.borrow_and_update();

        let (
            canvas_mode,
            android_cursor,
            client_cursor,
            turn_screen_off,
            audio_enabled,
            input_backend,
            fps,
            bitrate_kbps,
            max_long_edge,
            keyframe_interval_s,
            allow_sw,
        ) = {
            let st = self.shared.lock().unwrap();
            (
                st.canvas_mode,
                st.android_cursor,
                st.client_cursor,
                st.turn_screen_off,
                st.audio_enabled,
                st.input_backend,
                st.fps,
                st.bitrate_kbps,
                st.max_long_edge,
                st.keyframe_interval_s,
                st.allow_software_encoder,
            )
        };

        let bridge = match self.prepared_bridge.take() {
            Some(b) => b,
            None => SessionBridge::start(&self.source).await.map_err(|err| {
                ServerError::reason("failed to start session bridge", format!("{err:#}"))
            })?,
        };

        let disp = bridge.initial_display;
        let surface_w = self.desktop_size.width as u32;
        let surface_h = self.desktop_size.height as u32;
        let effective_fps = resolve_effective_fps(fps, disp.has_hw_avc);
        let auto_bitrate = bitrate_kbps == 0;
        let target_max_bitrate_kbps = resolve_target_bitrate_kbps(bitrate_kbps, disp.has_hw_avc);
        let effective_bitrate_kbps = target_max_bitrate_kbps;
        // SurfaceFlinger composites Display 0 centered inside `(surface_w, surface_h)` on GPU;
        // `input_vp` tracks that exact 1px projection rectangle for 1:1 pointer mapping!
        let input_vp = compute_surfaceflinger_projection(
            surface_w,
            surface_h,
            disp.logical_width,
            disp.logical_height,
        );
        let client_advertised_egfx = ctx.gfx_handle.is_some();

        tracing::info!(
            helper_mode = %bridge.spawn_mode,
            ?canvas_mode,
            egfx_pipeline = client_advertised_egfx,
            has_hw_avc = disp.has_hw_avc,
            align_w = disp.align_w,
            align_h = disp.align_h,
            logical_w = disp.logical_width,
            logical_h = disp.logical_height,
            rotation = disp.rotation,
            surface_w,
            surface_h,
            proj_w = input_vp.video_w,
            proj_h = input_vp.video_h,
            proj_ox = input_vp.origin_x,
            proj_oy = input_vp.origin_y,
            "session bridge started post-NLA"
        );

        let mut pending = VecDeque::with_capacity(2);
        pending.push_back(if client_cursor {
            DisplayUpdate::DefaultPointer
        } else {
            DisplayUpdate::HidePointer
        });
        bridge.set_android_cursor(android_cursor);
        if turn_screen_off {
            bridge.set_screen_off(true);
        }

        let mode = if let Some(gfx_handle) = ctx.gfx_handle {
            bridge
                .start_avc(
                    surface_w,
                    surface_h,
                    effective_fps,
                    effective_bitrate_kbps,
                    keyframe_interval_s,
                    allow_sw,
                )
                .await
                .map_err(|err| {
                    ServerError::reason("failed to start GPU AVC stream", format!("{err:#}"))
                })?;

            let mut ready_rx = self.egfx_hub.subscribe_ready();
            let _ = ready_rx.borrow_and_update();
            let mut declined_rx = self.egfx_hub.subscribe_declined();
            let _ = declined_rx.borrow_and_update();

            let now = Instant::now();
            StreamingMode::EgfxAvc420(Box::new(EgfxSession {
                gfx_handle,
                ready_rx,
                declined_rx,
                topology: None,
                gop_gate: GopBackpressureGate::new(DEFAULT_MAX_FRAMES_IN_FLIGHT),
                expected_seq: None,
                last_seen_seq: None,
                cached_idr: None,
                auto_bitrate,
                has_hw_avc: disp.has_hw_avc,
                active_bitrate_kbps: effective_bitrate_kbps,
                max_auto_bitrate_kbps: target_max_bitrate_kbps,
                last_abr_change: now,
                smooth_since: now,
            }))
        } else {
            bridge
                .start_rgba(surface_w, surface_h, effective_fps.min(30))
                .await
                .map_err(|err| {
                    ServerError::reason("failed to start fallback RGBA capture", format!("{err:#}"))
                })?;
            if let Some(black) =
                make_black_canvas(self.desktop_size.width, self.desktop_size.height)
            {
                pending.push_back(DisplayUpdate::Bitmap(black));
            }
            StreamingMode::LegacyRgba
        };

        let uinput_dev = if input_backend == InputBackendPolicy::Uinput {
            match UinputDevice::open(disp.logical_width, disp.logical_height) {
                Ok(dev) => {
                    tracing::info!(
                        w = disp.logical_width,
                        h = disp.logical_height,
                        "activated /dev/uinput input backend"
                    );
                    Some(dev)
                }
                Err(err) => {
                    tracing::warn!(%err, "failed to open /dev/uinput; falling back to helper InputManager");
                    None
                }
            }
        } else {
            None
        };

        {
            let mut st = self.shared.lock().unwrap();
            st.clear_session();
            st.viewport = Some(input_vp);
            st.display_info = Some(disp);
            st.input_tx = Some(bridge.input_sender());
            st.uinput = uinput_dev;
        }

        let (remote_clip_tx, remote_clip_rx) = mpsc::unbounded_channel::<String>();
        let clipboard_session_id = self.clipboard_hub.attach_session(remote_clip_tx);
        let (audio_session_id, mut audio_neg_rx) = self.audio_hub.attach_session();
        let initial_audio_spec = *audio_neg_rx.borrow_and_update();
        let started_audio_spec = if audio_enabled && let Some(spec) = initial_audio_spec {
            bridge.start_audio(spec.sample_rate, spec.channels);
            Some(spec)
        } else {
            None
        };

        Ok(Box::new(AndroidDisplayUpdates {
            shared: self.shared.clone(),
            egfx_hub: self.egfx_hub.clone(),
            clipboard_hub: self.clipboard_hub.clone(),
            clipboard_session_id,
            remote_clip_rx,
            audio_hub: self.audio_hub.clone(),
            audio_session_id,
            audio_rx,
            audio_neg_rx,
            active_audio_enabled: audio_enabled,
            active_audio_spec: initial_audio_spec,
            started_audio_spec,
            bridge,
            canvas_mode,
            client_max_bounds: self.client_max_bounds,
            desktop_size: self.desktop_size,
            surface_w,
            surface_h,
            fps: effective_fps,
            bitrate_kbps: effective_bitrate_kbps,
            max_long_edge,
            keyframe_interval_s,
            allow_sw,
            layout_rx,
            pending_layout: None,
            redraw_rx,
            cursor_rx,
            screen_off_rx,
            bitrate_rx,
            active_android_cursor: android_cursor,
            active_client_cursor: client_cursor,
            active_screen_off: turn_screen_off,
            mode,
            pending,
        }))
    }
}

struct EgfxSession {
    gfx_handle: GfxServerHandle,
    ready_rx: watch::Receiver<u64>,
    declined_rx: watch::Receiver<bool>,
    topology: Option<EgfxSurfaceTopology>,
    gop_gate: GopBackpressureGate,
    expected_seq: Option<u64>,
    last_seen_seq: Option<u64>,
    cached_idr: Option<AvcFramePacket>,
    auto_bitrate: bool,
    has_hw_avc: bool,
    active_bitrate_kbps: u32,
    max_auto_bitrate_kbps: u32,
    last_abr_change: Instant,
    smooth_since: Instant,
}

enum StreamingMode {
    EgfxAvc420(Box<EgfxSession>),
    LegacyRgba,
}

struct AndroidDisplayUpdates {
    shared: Arc<Mutex<ActiveSessionState>>,
    egfx_hub: EgfxSignalHub,
    clipboard_hub: ClipboardHub,
    clipboard_session_id: u64,
    remote_clip_rx: mpsc::UnboundedReceiver<String>,
    audio_hub: AudioHub,
    audio_session_id: u64,
    audio_rx: watch::Receiver<bool>,
    audio_neg_rx: watch::Receiver<Option<AudioFormatSpec>>,
    active_audio_enabled: bool,
    active_audio_spec: Option<AudioFormatSpec>,
    started_audio_spec: Option<AudioFormatSpec>,
    bridge: SessionBridge,
    canvas_mode: CanvasMode,
    client_max_bounds: DesktopSize,
    desktop_size: DesktopSize,
    surface_w: u32,
    surface_h: u32,
    fps: u32,
    bitrate_kbps: u32,
    max_long_edge: u32,
    keyframe_interval_s: u32,
    allow_sw: bool,
    layout_rx: watch::Receiver<Option<DesktopSize>>,
    pending_layout: Option<(DesktopSize, tokio::time::Instant)>,
    redraw_rx: watch::Receiver<u64>,
    cursor_rx: watch::Receiver<(bool, bool)>,
    screen_off_rx: watch::Receiver<bool>,
    bitrate_rx: watch::Receiver<u32>,
    active_android_cursor: bool,
    active_client_cursor: bool,
    active_screen_off: bool,
    mode: StreamingMode,
    pending: VecDeque<DisplayUpdate>,
}

impl AndroidDisplayUpdates {
    fn sync_audio_capture_state(&mut self) {
        let desired = if self.active_audio_enabled {
            self.active_audio_spec
        } else {
            None
        };
        if desired == self.started_audio_spec {
            return;
        }
        match desired {
            Some(spec) => {
                tracing::info!(
                    sample_rate = spec.sample_rate,
                    channels = spec.channels,
                    "starting Android REMOTE_SUBMIX audio capture for RDPSND"
                );
                self.bridge.start_audio(spec.sample_rate, spec.channels);
                self.started_audio_spec = Some(spec);
            }
            None => {
                tracing::info!(
                    "stopping Android REMOTE_SUBMIX audio capture (restoring local speaker)"
                );
                self.bridge.stop_audio();
                self.started_audio_spec = None;
            }
        }
    }

    fn try_activate_egfx_surface(&mut self) {
        let StreamingMode::EgfxAvc420(egfx) = &mut self.mode else {
            return;
        };
        let _ = egfx.ready_rx.borrow_and_update();
        if let Some(topo) = configure_egfx_viewport_surface(
            &egfx.gfx_handle,
            &self.egfx_hub,
            self.desktop_size.width,
            self.desktop_size.height,
        ) {
            egfx.topology = Some(topo);
            egfx.gop_gate.on_reset_or_rotate();
            egfx.expected_seq = None;
            if self.canvas_mode == CanvasMode::Device {
                self.pending
                    .push_back(DisplayUpdate::GraphicsResize(self.desktop_size));
            }

            if let Some(idr) = egfx.cached_idr.clone()
                && idr.width == self.surface_w
                && idr.height == self.surface_h
            {
                dispatch_avc_packet_to_egfx(egfx, &self.egfx_hub, &self.bridge, &idr, false);
                egfx.expected_seq = Some(idr.seq.wrapping_add(1));
                if egfx.last_seen_seq != Some(idr.seq) {
                    egfx.gop_gate.on_sequence_gap();
                    self.bridge.request_keyframe();
                }
            } else {
                self.bridge.request_keyframe();
            }
        }
    }

    fn apply_debounced_client_resize(&mut self, requested: DesktopSize) -> Option<DisplayUpdate> {
        self.client_max_bounds = requested;
        if self.canvas_mode != CanvasMode::Client {
            return None;
        }

        let cur_disp = self
            .shared
            .lock()
            .unwrap()
            .display_info
            .unwrap_or(self.bridge.initial_display);
        let max_edge = if cur_disp.has_hw_avc {
            self.max_long_edge
        } else {
            self.max_long_edge.min(1920)
        };
        let max_mbs = if cur_disp.has_hw_avc { 36_864 } else { 8_192 };
        let (aw, ah) = fit_aligned_canvas(
            requested.width as u32,
            requested.height as u32,
            max_edge,
            max_mbs,
            cur_disp.align_w,
            cur_disp.align_h,
        );
        let new_desktop = DesktopSize {
            width: aw as u16,
            height: ah as u16,
        };
        if new_desktop == self.desktop_size {
            return None;
        }

        self.desktop_size = new_desktop;
        self.surface_w = aw;
        self.surface_h = ah;
        let input_vp = compute_surfaceflinger_projection(
            aw,
            ah,
            cur_disp.logical_width,
            cur_disp.logical_height,
        );
        {
            let mut st = self.shared.lock().unwrap();
            st.viewport = Some(input_vp);
        }

        tracing::info!(
            surface_w = aw,
            surface_h = ah,
            proj_w = input_vp.video_w,
            proj_h = input_vp.video_h,
            proj_ox = input_vp.origin_x,
            proj_oy = input_vp.origin_y,
            "applied settled client window resize (MS-RDPEDISP)"
        );

        match &mut self.mode {
            StreamingMode::EgfxAvc420(egfx) => {
                egfx.cached_idr = None;
                egfx.expected_seq = None;
                egfx.last_seen_seq = None;
                egfx.gop_gate.on_reset_or_rotate();
                egfx.topology = configure_egfx_viewport_surface(
                    &egfx.gfx_handle,
                    &self.egfx_hub,
                    new_desktop.width,
                    new_desktop.height,
                );
                self.bridge.request_avc(
                    aw,
                    ah,
                    self.fps,
                    self.bitrate_kbps,
                    self.keyframe_interval_s,
                    self.allow_sw,
                );
                Some(DisplayUpdate::GraphicsResize(new_desktop))
            }
            StreamingMode::LegacyRgba => Some(DisplayUpdate::Resize(new_desktop)),
        }
    }
}

fn dispatch_avc_packet_to_egfx(
    egfx: &mut EgfxSession,
    hub: &EgfxSignalHub,
    bridge: &SessionBridge,
    pkt: &AvcFramePacket,
    check_seq: bool,
) {
    let Some(topo) = egfx.topology else {
        return;
    };

    if check_seq {
        if let Some(exp) = egfx.expected_seq
            && pkt.seq != exp
        {
            tracing::debug!(
                expected = exp,
                got = pkt.seq,
                "AVC frame sequence discontinuity detected; gating GOP until fresh IDR"
            );
            egfx.gop_gate.on_sequence_gap();
        }
        egfx.expected_seq = Some(pkt.seq.wrapping_add(1));
    }

    let (in_flight, max_in_flight) = {
        let gfx = egfx.gfx_handle.lock().unwrap();
        (gfx.frames_in_flight(), gfx.max_frames_in_flight())
    };
    egfx.gop_gate.sync_in_flight(in_flight, max_in_flight);
    maybe_adapt_auto_bitrate(egfx, bridge, in_flight, false);

    match egfx
        .gop_gate
        .on_frame(pkt.is_complete_idr, pkt.is_complete_idr)
    {
        FrameDecision::Send => {
            let ts_ms = ((pkt.pts_us / 1000) & 0xFFFF_FFFF) as u32;
            match submit_egfx_avc420_au(&egfx.gfx_handle, hub, topo, &pkt.data, ts_ms) {
                Ok(_frame_id) => {}
                Err(FrameSubmissionError::Backpressured { .. }) => {
                    maybe_adapt_auto_bitrate(egfx, bridge, in_flight, true);
                    egfx.gop_gate.on_sequence_gap();
                    bridge.request_keyframe();
                }
                Err(
                    FrameSubmissionError::NotReady | FrameSubmissionError::UnknownSurface { .. },
                ) => {
                    egfx.topology = None;
                    egfx.gop_gate.on_reset_or_rotate();
                }
                Err(err) => {
                    tracing::warn!(%err, "EGFX AVC420 frame submission rejected");
                }
            }
        }
        FrameDecision::DropAndRequestKeyframe => {
            maybe_adapt_auto_bitrate(egfx, bridge, in_flight, true);
            bridge.request_keyframe();
        }
        FrameDecision::DropWaitingForIdr => {}
    }
}

fn resolve_effective_fps(cfg_fps: u32, has_hw_avc: bool) -> u32 {
    if cfg_fps == 0 {
        if has_hw_avc { 60 } else { 30 }
    } else {
        cfg_fps.clamp(1, 120)
    }
}

fn resolve_target_bitrate_kbps(cfg_bitrate_kbps: u32, has_hw_avc: bool) -> u32 {
    if cfg_bitrate_kbps == 0 {
        if has_hw_avc { 16_000 } else { 12_000 }
    } else {
        cfg_bitrate_kbps.clamp(200, 100_000)
    }
}

/// Real-time Adaptive Bitrate (ABR) when `bitrate_kbps = 0` (`Auto`):
/// steps down promptly under RDPGFX frame-ack congestion (`in_flight >= 6` or backpressure),
/// and steps smoothly back up after 4s of low-latency delivery (`in_flight <= 2`), applying
/// `MediaCodec.PARAMETER_KEY_VIDEO_BITRATE` dynamically without restarting the encoder.
fn maybe_adapt_auto_bitrate(
    egfx: &mut EgfxSession,
    bridge: &SessionBridge,
    in_flight: u32,
    congested: bool,
) {
    if !egfx.auto_bitrate {
        return;
    }
    const LADDER: &[u32] = &[4_000, 8_000, 12_000, 16_000];
    let now = Instant::now();
    if congested || in_flight >= 6 {
        egfx.smooth_since = now;
        if now.duration_since(egfx.last_abr_change) >= Duration::from_millis(1500)
            && let Some(&lower) = LADDER.iter().rev().find(|&&b| b < egfx.active_bitrate_kbps)
        {
            egfx.active_bitrate_kbps = lower;
            egfx.last_abr_change = now;
            tracing::info!(
                bitrate_kbps = lower,
                in_flight,
                "auto-ABR stepping video bitrate down under congestion"
            );
            bridge.set_bitrate(lower);
        }
    } else if in_flight <= 2 {
        if egfx.active_bitrate_kbps < egfx.max_auto_bitrate_kbps
            && now.duration_since(egfx.smooth_since) >= Duration::from_secs(4)
            && now.duration_since(egfx.last_abr_change) >= Duration::from_secs(4)
            && let Some(&higher) = LADDER
                .iter()
                .find(|&&b| b > egfx.active_bitrate_kbps && b <= egfx.max_auto_bitrate_kbps)
        {
            egfx.active_bitrate_kbps = higher;
            egfx.last_abr_change = now;
            egfx.smooth_since = now;
            tracing::info!(
                bitrate_kbps = higher,
                in_flight,
                "auto-ABR stepping video bitrate up on smooth delivery"
            );
            bridge.set_bitrate(higher);
        }
    } else {
        egfx.smooth_since = now;
    }
}

#[async_trait::async_trait]
impl RdpServerDisplayUpdates for AndroidDisplayUpdates {
    async fn next_update(&mut self) -> ServerResult<Option<DisplayUpdate>> {
        loop {
            if let Some(up) = self.pending.pop_front() {
                return Ok(Some(up));
            }

            if let StreamingMode::EgfxAvc420(egfx) = &self.mode
                && egfx.topology.is_none()
                && egfx.gfx_handle.lock().unwrap().is_ready()
            {
                self.try_activate_egfx_surface();
            }

            enum SelectOutcome {
                EgfxReadyChanged,
                EgfxDeclined,
                LayoutChanged(Option<DesktopSize>),
                LayoutDebounced(DesktopSize),
                RedrawRequested,
                CursorConfigChanged((bool, bool)),
                ScreenOffChanged(bool),
                AudioConfigChanged(bool),
                AudioNegotiatedChanged(Option<AudioFormatSpec>),
                BitrateConfigChanged(u32),
                RemoteClipboardText(String),
                Bridge(Option<SessionEvent>),
            }

            let pending_layout = self.pending_layout;
            let outcome = match &mut self.mode {
                StreamingMode::EgfxAvc420(egfx) => {
                    tokio::select! {
                        biased;
                        res = egfx.ready_rx.changed() => {
                            if res.is_ok() {
                                SelectOutcome::EgfxReadyChanged
                            } else {
                                SelectOutcome::Bridge(self.bridge.next_event().await)
                            }
                        }
                        res = egfx.declined_rx.changed() => {
                            if res.is_ok() && *egfx.declined_rx.borrow_and_update() {
                                SelectOutcome::EgfxDeclined
                            } else {
                                continue;
                            }
                        }
                        Ok(()) = self.cursor_rx.changed() => {
                            let pair = *self.cursor_rx.borrow_and_update();
                            SelectOutcome::CursorConfigChanged(pair)
                        }
                        Ok(()) = self.screen_off_rx.changed() => {
                            let off = *self.screen_off_rx.borrow_and_update();
                            SelectOutcome::ScreenOffChanged(off)
                        }
                        Ok(()) = self.audio_rx.changed() => {
                            let enabled = *self.audio_rx.borrow_and_update();
                            SelectOutcome::AudioConfigChanged(enabled)
                        }
                        Ok(()) = self.audio_neg_rx.changed() => {
                            let spec = *self.audio_neg_rx.borrow_and_update();
                            SelectOutcome::AudioNegotiatedChanged(spec)
                        }
                        Ok(()) = self.bitrate_rx.changed() => {
                            let br = *self.bitrate_rx.borrow_and_update();
                            SelectOutcome::BitrateConfigChanged(br)
                        }
                        Ok(()) = self.layout_rx.changed() => {
                            let sz = *self.layout_rx.borrow_and_update();
                            SelectOutcome::LayoutChanged(sz)
                        }
                        () = async {
                            match pending_layout {
                                Some((_, deadline)) => tokio::time::sleep_until(deadline).await,
                                None => std::future::pending().await,
                            }
                        } => {
                            let (sz, _) = pending_layout.unwrap();
                            SelectOutcome::LayoutDebounced(sz)
                        }
                        Ok(()) = self.redraw_rx.changed() => {
                            let _ = *self.redraw_rx.borrow_and_update();
                            SelectOutcome::RedrawRequested
                        }
                        Some(text) = self.remote_clip_rx.recv() => {
                            SelectOutcome::RemoteClipboardText(text)
                        }
                        ev = self.bridge.next_event() => SelectOutcome::Bridge(ev),
                    }
                }
                StreamingMode::LegacyRgba => {
                    tokio::select! {
                        biased;
                        Ok(()) = self.cursor_rx.changed() => {
                            let pair = *self.cursor_rx.borrow_and_update();
                            SelectOutcome::CursorConfigChanged(pair)
                        }
                        Ok(()) = self.screen_off_rx.changed() => {
                            let off = *self.screen_off_rx.borrow_and_update();
                            SelectOutcome::ScreenOffChanged(off)
                        }
                        Ok(()) = self.audio_rx.changed() => {
                            let enabled = *self.audio_rx.borrow_and_update();
                            SelectOutcome::AudioConfigChanged(enabled)
                        }
                        Ok(()) = self.audio_neg_rx.changed() => {
                            let spec = *self.audio_neg_rx.borrow_and_update();
                            SelectOutcome::AudioNegotiatedChanged(spec)
                        }
                        Ok(()) = self.bitrate_rx.changed() => {
                            let br = *self.bitrate_rx.borrow_and_update();
                            SelectOutcome::BitrateConfigChanged(br)
                        }
                        Ok(()) = self.layout_rx.changed() => {
                            let sz = *self.layout_rx.borrow_and_update();
                            SelectOutcome::LayoutChanged(sz)
                        }
                        () = async {
                            match pending_layout {
                                Some((_, deadline)) => tokio::time::sleep_until(deadline).await,
                                None => std::future::pending().await,
                            }
                        } => {
                            let (sz, _) = pending_layout.unwrap();
                            SelectOutcome::LayoutDebounced(sz)
                        }
                        Some(text) = self.remote_clip_rx.recv() => {
                            SelectOutcome::RemoteClipboardText(text)
                        }
                        ev = self.bridge.next_event() => SelectOutcome::Bridge(ev),
                    }
                }
            };

            match outcome {
                SelectOutcome::EgfxReadyChanged => {
                    self.try_activate_egfx_surface();
                }
                SelectOutcome::LayoutChanged(maybe_sz) => {
                    if let Some(sz) = maybe_sz {
                        if sz == self.desktop_size {
                            self.pending_layout = None;
                        } else {
                            self.pending_layout =
                                Some((sz, tokio::time::Instant::now() + LAYOUT_RESIZE_DEBOUNCE));
                        }
                    }
                }
                SelectOutcome::LayoutDebounced(sz) => {
                    self.pending_layout = None;
                    if let Some(up) = self.apply_debounced_client_resize(sz) {
                        return Ok(Some(up));
                    }
                }
                SelectOutcome::RedrawRequested => {
                    let _ = self.redraw_rx.borrow_and_update();
                    self.bridge.request_keyframe();
                }
                SelectOutcome::CursorConfigChanged((android_cur, client_cur)) => {
                    if android_cur != self.active_android_cursor {
                        self.active_android_cursor = android_cur;
                        self.bridge.set_android_cursor(android_cur);
                    }
                    if client_cur != self.active_client_cursor {
                        self.active_client_cursor = client_cur;
                        return Ok(Some(if client_cur {
                            DisplayUpdate::DefaultPointer
                        } else {
                            DisplayUpdate::HidePointer
                        }));
                    }
                }
                SelectOutcome::ScreenOffChanged(off) => {
                    if off != self.active_screen_off {
                        self.active_screen_off = off;
                        self.bridge.set_screen_off(off);
                    }
                }
                SelectOutcome::AudioConfigChanged(enabled) => {
                    if enabled != self.active_audio_enabled {
                        self.active_audio_enabled = enabled;
                        self.sync_audio_capture_state();
                    }
                }
                SelectOutcome::AudioNegotiatedChanged(spec) => {
                    self.active_audio_spec = spec;
                    self.sync_audio_capture_state();
                }
                SelectOutcome::BitrateConfigChanged(cfg_br) => {
                    if let StreamingMode::EgfxAvc420(egfx) = &mut self.mode {
                        let auto = cfg_br == 0;
                        let target = resolve_target_bitrate_kbps(cfg_br, egfx.has_hw_avc);
                        egfx.auto_bitrate = auto;
                        egfx.max_auto_bitrate_kbps = target;
                        egfx.active_bitrate_kbps = target;
                        egfx.last_abr_change = Instant::now();
                        egfx.smooth_since = Instant::now();
                        self.bitrate_kbps = target;
                        tracing::info!(
                            auto_bitrate = auto,
                            bitrate_kbps = target,
                            "applied live video bitrate update without dropping session"
                        );
                        self.bridge.set_bitrate(target);
                    }
                }
                SelectOutcome::RemoteClipboardText(text) => {
                    self.bridge.set_clipboard(text);
                }
                SelectOutcome::EgfxDeclined => {
                    tracing::warn!(
                        "client declined AVC420 EGFX; switching session to fallback RGBA mode"
                    );
                    self.mode = StreamingMode::LegacyRgba;
                    self.bridge
                        .request_rgba(self.surface_w, self.surface_h, self.fps.min(30));
                    if let Some(black) =
                        make_black_canvas(self.desktop_size.width, self.desktop_size.height)
                    {
                        return Ok(Some(DisplayUpdate::Bitmap(black)));
                    }
                }
                SelectOutcome::Bridge(None) => return Ok(None),
                SelectOutcome::Bridge(Some(SessionEvent::ClipboardChanged(text))) => {
                    self.clipboard_hub.on_android_clipboard_changed(text);
                }
                SelectOutcome::Bridge(Some(SessionEvent::AudioPcm(pkt))) => {
                    if self.active_audio_enabled {
                        self.audio_hub.send_pcm_wave(pkt.pts_us, pkt.data.to_vec());
                    }
                }
                SelectOutcome::Bridge(Some(SessionEvent::DisplayChanged(new_disp))) => {
                    let mut desktop_resized = None;
                    if self.canvas_mode == CanvasMode::Device {
                        let new_desktop = compute_device_desktop_for_client(
                            self.client_max_bounds,
                            new_disp,
                            self.max_long_edge,
                        );
                        if new_desktop != self.desktop_size {
                            self.desktop_size = new_desktop;
                            self.surface_w = new_desktop.width as u32;
                            self.surface_h = new_desktop.height as u32;
                            desktop_resized = Some(new_desktop);
                        }
                    }

                    let input_vp = compute_surfaceflinger_projection(
                        self.surface_w,
                        self.surface_h,
                        new_disp.logical_width,
                        new_disp.logical_height,
                    );
                    {
                        let mut st = self.shared.lock().unwrap();
                        st.viewport = Some(input_vp);
                        st.display_info = Some(new_disp);
                    }
                    tracing::info!(
                        ?self.canvas_mode,
                        rotation = new_disp.rotation,
                        logical_w = new_disp.logical_width,
                        logical_h = new_disp.logical_height,
                        surface_w = self.surface_w,
                        surface_h = self.surface_h,
                        proj_w = input_vp.video_w,
                        proj_h = input_vp.video_h,
                        proj_ox = input_vp.origin_x,
                        proj_oy = input_vp.origin_y,
                        "orientation update applied"
                    );

                    match &mut self.mode {
                        StreamingMode::EgfxAvc420(egfx) => {
                            if let Some(new_sz) = desktop_resized {
                                egfx.cached_idr = None;
                                egfx.expected_seq = None;
                                egfx.last_seen_seq = None;
                                egfx.gop_gate.on_reset_or_rotate();
                                egfx.topology = configure_egfx_viewport_surface(
                                    &egfx.gfx_handle,
                                    &self.egfx_hub,
                                    new_sz.width,
                                    new_sz.height,
                                );
                                self.bridge.request_avc(
                                    self.surface_w,
                                    self.surface_h,
                                    self.fps,
                                    self.bitrate_kbps,
                                    self.keyframe_interval_s,
                                    self.allow_sw,
                                );
                                return Ok(Some(DisplayUpdate::GraphicsResize(new_sz)));
                            }
                            // In `CanvasMode::Client`, `(surface_w, surface_h)` stays constant across
                            // rotation while SurfaceFlinger re-projects Display 0 inside the existing
                            // VirtualDisplay surface — zero ResetGraphics or MediaCodec teardown needed!
                            self.bridge.request_keyframe();
                        }
                        StreamingMode::LegacyRgba => {
                            if let Some(new_sz) = desktop_resized {
                                return Ok(Some(DisplayUpdate::Resize(new_sz)));
                            }
                            self.bridge.request_rgba(
                                self.surface_w,
                                self.surface_h,
                                self.fps.min(30),
                            );
                            if let Some(black) =
                                make_black_canvas(self.desktop_size.width, self.desktop_size.height)
                            {
                                return Ok(Some(DisplayUpdate::Bitmap(black)));
                            }
                        }
                    }
                }
                SelectOutcome::Bridge(Some(SessionEvent::AvcFrame(pkt))) => {
                    if pkt.width != self.surface_w || pkt.height != self.surface_h {
                        continue;
                    }
                    if let StreamingMode::EgfxAvc420(egfx) = &mut self.mode {
                        egfx.last_seen_seq = Some(pkt.seq);
                        if pkt.is_complete_idr {
                            egfx.cached_idr = Some(pkt.clone());
                        }
                        if egfx.topology.is_some() {
                            dispatch_avc_packet_to_egfx(
                                egfx,
                                &self.egfx_hub,
                                &self.bridge,
                                &pkt,
                                true,
                            );
                        }
                    }
                }
                SelectOutcome::Bridge(Some(SessionEvent::RgbaFrame(frame))) => {
                    if !matches!(self.mode, StreamingMode::LegacyRgba) {
                        continue;
                    }
                    if frame.width != self.surface_w || frame.height != self.surface_h {
                        continue;
                    }
                    let (Some(w), Some(h), Some(stride)) = (
                        NonZeroU16::new(frame.width as u16),
                        NonZeroU16::new(frame.height as u16),
                        NonZeroUsize::new((frame.width as usize) * 4),
                    ) else {
                        continue;
                    };

                    return Ok(Some(DisplayUpdate::Bitmap(BitmapUpdate {
                        x: 0,
                        y: 0,
                        width: w,
                        height: h,
                        format: PixelFormat::RgbA32,
                        data: frame.data,
                        stride,
                    })));
                }
            }
        }
    }
}

impl Drop for AndroidDisplayUpdates {
    fn drop(&mut self) {
        self.clipboard_hub.detach_session(self.clipboard_session_id);
        self.audio_hub.detach_session(self.audio_session_id);
        if let Ok(mut st) = self.shared.lock() {
            st.clear_session();
        }
    }
}

struct AndroidRdpInput {
    shared: Arc<Mutex<ActiveSessionState>>,
}

impl RdpServerInputHandler for AndroidRdpInput {
    fn keyboard(&mut self, event: KeyboardEvent) {
        let mut st = self.shared.lock().unwrap();
        match event {
            KeyboardEvent::Pressed {
                code,
                extended,
                extended1,
            } => {
                if extended1 {
                    return;
                }
                st.update_modifier(code, extended, true);
                let mods = st.modifier_state();

                if let Some(intercepted) = st.shortcuts.match_keydown(code, extended, mods) {
                    st.flush_held_keys();
                    if let Some(tx) = &st.input_tx {
                        match intercepted {
                            InterceptedShortcut::RotateScreen => {
                                tracing::info!(
                                    "intercepted rotation shortcut; flushed modifiers and rotating"
                                );
                                tx.send(InputCommand::Rotate);
                            }
                            InterceptedShortcut::NavigateKey(nav_keycode) => {
                                if let Some(u) = &st.uinput {
                                    u.key_android(nav_keycode, true);
                                    u.key_android(nav_keycode, false);
                                } else {
                                    tx.send(InputCommand::Key {
                                        keycode: nav_keycode,
                                        down: true,
                                        meta: 0,
                                    });
                                    tx.send(InputCommand::Key {
                                        keycode: nav_keycode,
                                        down: false,
                                        meta: 0,
                                    });
                                }
                            }
                        }
                    }
                    return;
                }

                st.pressed_keys.on_key_down(ScancodeKey { code, extended });
                let meta = st.meta_state();
                if let Some(keycode) = scancode_to_android_keycode(code, extended) {
                    if let Some(u) = &st.uinput {
                        u.key_android(keycode, true);
                    } else if let Some(tx) = &st.input_tx {
                        tx.send(InputCommand::Key {
                            keycode,
                            down: true,
                            meta,
                        });
                    }
                }
            }
            KeyboardEvent::Released {
                code,
                extended,
                extended1,
            } => {
                if extended1 {
                    return;
                }
                st.update_modifier(code, extended, false);
                if !st.pressed_keys.on_key_up(ScancodeKey { code, extended }) {
                    return;
                }
                let meta = st.meta_state();
                if let Some(keycode) = scancode_to_android_keycode(code, extended) {
                    if let Some(u) = &st.uinput {
                        u.key_android(keycode, false);
                    } else if let Some(tx) = &st.input_tx {
                        tx.send(InputCommand::Key {
                            keycode,
                            down: false,
                            meta,
                        });
                    }
                }
            }
            KeyboardEvent::UnicodePressed(code_unit) => {
                if let Some(tx) = &st.input_tx {
                    tx.send(InputCommand::Unicode { code_unit });
                }
            }
            KeyboardEvent::UnicodeReleased(_) | KeyboardEvent::Synchronize(_) => {}
        }
    }

    fn mouse(&mut self, event: MouseEvent) {
        let mut st = self.shared.lock().unwrap();
        let (Some(vp), Some(disp), Some(tx)) = (st.viewport, st.display_info, st.input_tx.clone())
        else {
            return;
        };

        match event {
            MouseEvent::Move { x, y } => {
                st.mouse_x = x;
                st.mouse_y = y;
                if let Some((lx, ly)) = map_client_pointer(
                    x as i32,
                    y as i32,
                    vp,
                    disp.logical_width,
                    disp.logical_height,
                    false,
                ) {
                    if let Some(u) = &st.uinput
                        && (st.mouse_buttons & ANDROID_BUTTON_PRIMARY) != 0
                    {
                        u.touch_move(lx, ly);
                    }
                    tx.send(InputCommand::Mouse {
                        op: "move",
                        x: lx,
                        y: ly,
                        buttons: st.mouse_buttons,
                        btn: 0,
                        vscroll: 0,
                        hscroll: 0,
                    });
                }
            }
            MouseEvent::RelMove { x, y } => {
                let nx = (st.mouse_x as i32 + x).clamp(0, (vp.desktop_w as i32) - 1) as u16;
                let ny = (st.mouse_y as i32 + y).clamp(0, (vp.desktop_h as i32) - 1) as u16;
                st.mouse_x = nx;
                st.mouse_y = ny;
                if let Some((lx, ly)) = map_client_pointer(
                    nx as i32,
                    ny as i32,
                    vp,
                    disp.logical_width,
                    disp.logical_height,
                    false,
                ) {
                    tx.send(InputCommand::Mouse {
                        op: "move",
                        x: lx,
                        y: ly,
                        buttons: st.mouse_buttons,
                        btn: 0,
                        vscroll: 0,
                        hscroll: 0,
                    });
                }
            }
            MouseEvent::Button {
                x,
                y,
                button,
                pressed,
            } => {
                st.mouse_x = x;
                st.mouse_y = y;
                dispatch_mouse_button(&mut st, &tx, vp, disp, x as i32, y as i32, button, pressed);
            }
            MouseEvent::ButtonRel {
                x,
                y,
                button,
                pressed,
            } => {
                let nx = (st.mouse_x as i32 + x).clamp(0, (vp.desktop_w as i32) - 1) as u16;
                let ny = (st.mouse_y as i32 + y).clamp(0, (vp.desktop_h as i32) - 1) as u16;
                st.mouse_x = nx;
                st.mouse_y = ny;
                dispatch_mouse_button(
                    &mut st, &tx, vp, disp, nx as i32, ny as i32, button, pressed,
                );
            }
            MouseEvent::VerticalScroll { value } => {
                if let Some((lx, ly)) = map_client_pointer(
                    st.mouse_x as i32,
                    st.mouse_y as i32,
                    vp,
                    disp.logical_width,
                    disp.logical_height,
                    false,
                ) {
                    tx.send(InputCommand::Mouse {
                        op: "scroll",
                        x: lx,
                        y: ly,
                        buttons: st.mouse_buttons,
                        btn: 0,
                        vscroll: value as i32,
                        hscroll: 0,
                    });
                }
            }
            MouseEvent::HorizontalScroll { value } => {
                if let Some((lx, ly)) = map_client_pointer(
                    st.mouse_x as i32,
                    st.mouse_y as i32,
                    vp,
                    disp.logical_width,
                    disp.logical_height,
                    false,
                ) {
                    tx.send(InputCommand::Mouse {
                        op: "scroll",
                        x: lx,
                        y: ly,
                        buttons: st.mouse_buttons,
                        btn: 0,
                        vscroll: 0,
                        hscroll: value as i32,
                    });
                }
            }
            MouseEvent::Scroll { x, y } => {
                if let Some((lx, ly)) = map_client_pointer(
                    st.mouse_x as i32,
                    st.mouse_y as i32,
                    vp,
                    disp.logical_width,
                    disp.logical_height,
                    false,
                ) {
                    tx.send(InputCommand::Mouse {
                        op: "scroll",
                        x: lx,
                        y: ly,
                        buttons: st.mouse_buttons,
                        btn: 0,
                        vscroll: y,
                        hscroll: x,
                    });
                }
            }
            _ => {}
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn dispatch_mouse_button(
    st: &mut ActiveSessionState,
    tx: &InputCommandSender,
    vp: ViewportLayout,
    disp: DisplayInfoSnapshot,
    mx: i32,
    my: i32,
    button: MouseButton,
    pressed: bool,
) {
    if button == MouseButton::X1 {
        if st.mouse_back_button {
            if let Some(u) = &st.uinput {
                u.key_android(ANDROID_KEYCODE_BACK, pressed);
            } else {
                tx.send(InputCommand::Key {
                    keycode: ANDROID_KEYCODE_BACK,
                    down: pressed,
                    meta: st.meta_state(),
                });
            }
        }
        return;
    }

    let btn_bit = match button {
        MouseButton::Left => ANDROID_BUTTON_PRIMARY,
        MouseButton::Right => ANDROID_BUTTON_SECONDARY,
        MouseButton::Middle => ANDROID_BUTTON_TERTIARY,
        MouseButton::X2 => ANDROID_BUTTON_FORWARD,
        _ => return,
    };

    if pressed {
        let Some((lx, ly)) =
            map_client_pointer(mx, my, vp, disp.logical_width, disp.logical_height, true)
        else {
            return;
        };
        st.mouse_buttons |= btn_bit;
        if let Some(u) = &st.uinput
            && btn_bit == ANDROID_BUTTON_PRIMARY
        {
            u.touch_down(lx, ly);
        }
        tx.send(InputCommand::Mouse {
            op: "down",
            x: lx,
            y: ly,
            buttons: st.mouse_buttons,
            btn: btn_bit,
            vscroll: 0,
            hscroll: 0,
        });
    } else {
        let was_down = (st.mouse_buttons & btn_bit) != 0;
        st.mouse_buttons &= !btn_bit;
        if !was_down {
            return;
        }
        if let Some((lx, ly)) =
            map_client_pointer(mx, my, vp, disp.logical_width, disp.logical_height, false)
        {
            if let Some(u) = &st.uinput
                && btn_bit == ANDROID_BUTTON_PRIMARY
            {
                u.touch_up();
            }
            tx.send(InputCommand::Mouse {
                op: "up",
                x: lx,
                y: ly,
                buttons: st.mouse_buttons,
                btn: btn_bit,
                vscroll: 0,
                hscroll: 0,
            });
        }
    }
}

fn compute_initial_device_desktop(
    logical_w: u32,
    logical_h: u32,
    max_long_edge: u32,
) -> DesktopSize {
    // Default initial host target assumes ~1440px desktop height; `89%` (~1280px) keeps a
    // portrait phone window (`576x1280` for `1080x2400`) completely above the Windows taskbar
    // with zero scrollbars and zero Smart-Sizing blur.
    let (aw, ah) = fit_aligned_canvas(
        logical_w.max(256),
        logical_h.max(256),
        max_long_edge.clamp(256, 1280),
        8_192,
        16,
        16,
    );
    DesktopSize {
        width: aw as u16,
        height: ah as u16,
    }
}

fn compute_device_desktop_for_client(
    client_bounds: DesktopSize,
    disp: DisplayInfoSnapshot,
    max_long_edge: u32,
) -> DesktopSize {
    let max_edge = if disp.has_hw_avc {
        max_long_edge.clamp(256, 4096)
    } else {
        max_long_edge.clamp(256, 1920)
    };
    let max_mbs = if disp.has_hw_avc { 36_864 } else { 8_192 };

    let cw = (client_bounds.width as u32).max(256);
    let ch = (client_bounds.height as u32).max(256);
    let is_portrait_device = disp.logical_height > disp.logical_width;
    let is_landscape_host = cw > ch && ch >= 900;

    // Leave ~11% headroom for titlebar + Windows taskbar when fitting a tall portrait phone
    // into a landscape Windows monitor (e.g. 1440 -> 1280 -> 576x1280 for 1080x2400).
    let effective_max_edge = if is_portrait_device && is_landscape_host {
        let usable_h = ((ch * 89) / 100).max(256);
        max_edge.min(usable_h)
    } else {
        max_edge
    };

    let (aw, ah) = fit_aligned_canvas(
        disp.logical_width,
        disp.logical_height,
        effective_max_edge,
        max_mbs,
        disp.align_w,
        disp.align_h,
    );
    DesktopSize {
        width: aw as u16,
        height: ah as u16,
    }
}

fn make_black_canvas(width: u16, height: u16) -> Option<BitmapUpdate> {
    let w = NonZeroU16::new(width)?;
    let h = NonZeroU16::new(height)?;
    let stride = NonZeroUsize::new((width as usize) * 4)?;
    let total_pixels = (width as usize) * (height as usize);
    let mut rgba = vec![0u8; total_pixels * 4];
    for px in rgba.as_chunks_mut::<4>().0 {
        px[3] = 0xFF;
    }
    Some(BitmapUpdate {
        x: 0,
        y: 0,
        width: w,
        height: h,
        format: PixelFormat::RgbA32,
        data: Bytes::from(rgba),
        stride,
    })
}
