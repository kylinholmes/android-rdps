use std::borrow::Cow;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ironrdp_cliprdr::CliprdrClient;
use ironrdp_cliprdr::backend::{ClipboardMessage, CliprdrBackend};
use ironrdp_cliprdr::pdu::{
    ClipboardFormat, ClipboardFormatId, ClipboardGeneralCapabilityFlags, FileContentsRequest,
    FileContentsResponse, FormatDataRequest, FormatDataResponse, LockDataId,
};
use ironrdp_connector::sspi::generator::NetworkRequest;
use ironrdp_connector::{
    AudioPlaybackMode, BitmapConfig, ClientConnector, Config, ConnectionOutcome, ConnectorError,
    ConnectorErrorExt as _, ConnectorResult, Credentials, DesktopSize, ServerName,
};
use ironrdp_core::{IntoOwned as _, ReadCursor, decode_cursor, encode_vec, impl_as_any};
use ironrdp_dvc::DrdynvcClient;
use ironrdp_egfx::client::{
    BitmapUpdate as EgfxBitmapUpdate, GraphicsPipelineClient,
    GraphicsPipelineHandler as EgfxClientHandler, Surface as EgfxSurface,
};
use ironrdp_egfx::decode::{DecoderError, DecoderResult, H264Decoder, Yuv420Frame};
use ironrdp_egfx::pdu::{
    CapabilitySet as EgfxCapabilitySet, Codec1Type, SolidFillPdu, SurfaceToSurfacePdu,
};
use ironrdp_pdu::Action;
use ironrdp_pdu::fast_path::{FastPathHeader, FastPathUpdatePdu, UpdateCode};
use ironrdp_pdu::gcc::{self, KeyboardType};
use ironrdp_pdu::input::MousePdu;
use ironrdp_pdu::input::fast_path::{FastPathInput, FastPathInputEvent, KeyboardFlags};
use ironrdp_pdu::input::mouse::PointerFlags;
use ironrdp_pdu::mcs;
use ironrdp_pdu::rdp::capability_sets::{BitmapCodecs, MajorPlatformType, RailSupportLevel};
use ironrdp_pdu::rdp::client_info::{PerformanceFlags, TimezoneInfo};
use ironrdp_rdpsnd::client::{Rdpsnd as RdpsndClient, RdpsndClientHandler, RdpsndDvc};
use ironrdp_rdpsnd::pdu::{AudioFormat, PitchPdu, VolumePdu, WaveFormat};
use ironrdp_svc::client_encode_svc_messages;
use ironrdp_tokio::{FramedWrite as _, NetworkClient, TokioFramed};
use rdps_common::{CanvasMode, RdpsConfig, compute_nt_hash};
use rdps_server::{ServerTlsIdentity, build_rdp_server};
use rdps_video::{SessionSourceConfig, inspect_annex_b};
use tokio::net::TcpStream;

struct NoopNetworkClient;

impl NetworkClient for NoopNetworkClient {
    async fn send(&mut self, _req: &NetworkRequest) -> ConnectorResult<Vec<u8>> {
        Err(ConnectorError::general(
            "unexpected external KDC network request during NTLMv2 auth",
        ))
    }
}

fn make_client_config(
    username: &str,
    password: &str,
    domain: Option<&str>,
    enable_credssp: bool,
) -> Config {
    #[allow(deprecated)]
    Config {
        desktop_size: DesktopSize {
            width: 1280,
            height: 720,
        },
        monitor_layout: None,
        desktop_scale_factor: 100,
        desktop_physical_size: None,
        desktop_orientation: None,
        device_scale_factor: None,
        monitor_extended_layout: None,
        relative_mouse_input: false,
        enable_tls: true,
        enable_credssp,
        enable_standard_rdp_security: false,
        credentials: Credentials::UsernamePassword {
            username: username.to_string(),
            password: password.to_string(),
        },
        domain: domain.map(ToOwned::to_owned),
        client_build: 26100,
        client_name: "WIN11-TEST".to_string(),
        keyboard_type: KeyboardType::IBM_ENHANCED,
        keyboard_subtype: 0,
        keyboard_functional_keys_count: 12,
        keyboard_layout: 0x0409,
        connection_type: gcc::ConnectionType::Lan,
        ime_file_name: String::new(),
        bitmap: Some(BitmapConfig {
            lossy_compression: true,
            color_depth: 32,
            codecs: BitmapCodecs(Vec::new()),
            drawing_orders: false,
        }),
        dig_product_id: String::new(),
        client_dir: "C:\\Windows\\System32\\mstscax.dll".to_string(),
        alternate_shell: String::new(),
        work_dir: String::new(),
        remote_application_mode: false,
        rail_support_level: RailSupportLevel::empty(),
        platform: MajorPlatformType::WINDOWS,
        hardware_id: None,
        request_data: None,
        autologon: true,
        enable_audio_playback: false,
        enable_audio_capture: false,
        audio_playback_mode: Some(AudioPlaybackMode::Disabled),
        performance_flags: PerformanceFlags::DISABLE_WALLPAPER,
        license_cache: None,
        timezone_info: TimezoneInfo::default(),
        compression_type: None,
        enable_server_pointer: true,
        pointer_software_rendering: true,
        multitransport_flags: None,
        support_dyn_vc_gfx_protocol: false,
        rdp_version: gcc::RdpVersion::V10_12,
    }
}

#[derive(Debug, Default)]
struct SessionVerificationSummary {
    negotiated_width: u16,
    negotiated_height: u16,
    saw_default_pointer: bool,
    frame_updates: usize,
    total_frame_payload_bytes: usize,
}

async fn attempt_rdp_handshake(
    addr: SocketAddr,
    cfg: Config,
) -> anyhow::Result<(
    TokioFramed<ironrdp_tls::TlsStream<TcpStream>>,
    ironrdp_connector::ConnectionResult,
)> {
    let tcp = TcpStream::connect(addr).await?;
    let client_addr = tcp.local_addr()?;
    let mut framed = TokioFramed::new(tcp);
    let mut connector = ClientConnector::new(cfg, client_addr);

    let should_upgrade = ironrdp_tokio::connect_begin(&mut framed, &mut connector).await?;
    let tcp_stream = framed.into_inner_no_leftover();
    let (tls_stream, server_cert) = ironrdp_tls::upgrade(tcp_stream, "localhost").await?;
    let server_pub_key = ironrdp_tls::extract_tls_server_public_key(&server_cert)
        .ok_or_else(|| anyhow::anyhow!("missing TLS server public key"))?
        .to_vec();

    let upgraded = ironrdp_tokio::mark_as_upgraded(should_upgrade, &mut connector);
    let mut tls_framed = TokioFramed::new(tls_stream);
    let outcome = ironrdp_tokio::connect_finalize(
        upgraded,
        connector,
        &mut tls_framed,
        &mut NoopNetworkClient,
        ServerName::new("localhost"),
        server_pub_key,
        None,
    )
    .await?;

    match outcome {
        ConnectionOutcome::Connected(res) => Ok((tls_framed, res)),
        ConnectionOutcome::Redirected(_) => anyhow::bail!("unexpected server redirection"),
    }
}

async fn verify_active_session_frames_and_input(
    tls_framed: &mut TokioFramed<ironrdp_tls::TlsStream<TcpStream>>,
    conn_res: &ironrdp_connector::ConnectionResult,
    send_rotation_hotkey: bool,
) -> anyhow::Result<SessionVerificationSummary> {
    let mut summary = SessionVerificationSummary {
        negotiated_width: conn_res.desktop_size.width,
        negotiated_height: conn_res.desktop_size.height,
        ..Default::default()
    };

    // 1. Read initial Fast-Path updates until we observe both `DefaultPointer` and >= 2 frame updates.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
    while tokio::time::Instant::now() < deadline
        && (!summary.saw_default_pointer || summary.frame_updates < 2)
    {
        let (action, bytes) =
            tokio::time::timeout(Duration::from_secs(3), tls_framed.read_pdu()).await??;
        if action == Action::FastPath {
            let mut cursor = ReadCursor::new(&bytes);
            let _hdr: FastPathHeader = decode_cursor(&mut cursor)?;
            let upd: FastPathUpdatePdu<'_> = decode_cursor(&mut cursor)?;
            match upd.update_code {
                UpdateCode::DefaultPointer => {
                    summary.saw_default_pointer = true;
                }
                UpdateCode::Bitmap | UpdateCode::SurfaceCommands => {
                    summary.frame_updates += 1;
                    summary.total_frame_payload_bytes += upd.data.len();
                }
                _ => {}
            }
        }
    }

    // 2. Send Fast-Path mouse move + left click inside centered viewport (640, 360) + keyboard key.
    let mut events = vec![
        FastPathInputEvent::MouseEvent(MousePdu {
            flags: PointerFlags::MOVE,
            number_of_wheel_rotation_units: 0,
            x_position: 640,
            y_position: 360,
        }),
        FastPathInputEvent::MouseEvent(MousePdu {
            flags: PointerFlags::LEFT_BUTTON | PointerFlags::DOWN,
            number_of_wheel_rotation_units: 0,
            x_position: 640,
            y_position: 360,
        }),
        FastPathInputEvent::MouseEvent(MousePdu {
            flags: PointerFlags::LEFT_BUTTON,
            number_of_wheel_rotation_units: 0,
            x_position: 640,
            y_position: 360,
        }),
        // Esc -> Android KEYCODE_BACK
        FastPathInputEvent::KeyboardEvent(KeyboardFlags::empty(), 0x01),
        FastPathInputEvent::KeyboardEvent(KeyboardFlags::RELEASE, 0x01),
    ];

    if send_rotation_hotkey {
        // Ctrl+Alt+Shift+R
        events.extend([
            FastPathInputEvent::KeyboardEvent(KeyboardFlags::empty(), 0x1D), // LCtrl down
            FastPathInputEvent::KeyboardEvent(KeyboardFlags::empty(), 0x38), // LAlt down
            FastPathInputEvent::KeyboardEvent(KeyboardFlags::empty(), 0x2A), // LShift down
            FastPathInputEvent::KeyboardEvent(KeyboardFlags::empty(), 0x13), // R down
            FastPathInputEvent::KeyboardEvent(KeyboardFlags::RELEASE, 0x13),
            FastPathInputEvent::KeyboardEvent(KeyboardFlags::RELEASE, 0x2A),
            FastPathInputEvent::KeyboardEvent(KeyboardFlags::RELEASE, 0x38),
            FastPathInputEvent::KeyboardEvent(KeyboardFlags::RELEASE, 0x1D),
        ]);
    }

    let fp_input = FastPathInput::new(events)?;
    let encoded_input = encode_vec(&fp_input)?;
    tls_framed.write_all(&encoded_input).await?;

    // 3. Read at least one post-input frame update to prove session remains healthy.
    let before = summary.frame_updates;
    let post_deadline = tokio::time::Instant::now() + Duration::from_secs(4);
    while tokio::time::Instant::now() < post_deadline && summary.frame_updates <= before {
        if let Ok(Ok((Action::FastPath, bytes))) =
            tokio::time::timeout(Duration::from_millis(1500), tls_framed.read_pdu()).await
        {
            let mut cursor = ReadCursor::new(&bytes);
            if decode_cursor::<FastPathHeader>(&mut cursor).is_ok()
                && let Ok(upd) = decode_cursor::<FastPathUpdatePdu<'_>>(&mut cursor)
                && matches!(
                    upd.update_code,
                    UpdateCode::Bitmap | UpdateCode::SurfaceCommands
                )
            {
                summary.frame_updates += 1;
                summary.total_frame_payload_bytes += upd.data.len();
            }
        } else {
            break;
        }
    }

    Ok(summary)
}

#[tokio::test]
async fn e2e_nla_auth_domain_prefix_frames_and_fastpath_input() {
    let tmp_dir = std::env::temp_dir().join(format!("rdps-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    let cert_path = tmp_dir.join("cert.pem");
    let key_path = tmp_dir.join("key.pem");
    let tls = ServerTlsIdentity::load_or_generate(&cert_path, &key_path).unwrap();

    let password = "M1TestPassword#2026";
    let cfg = RdpsConfig {
        bind_addr: "127.0.0.1".to_string(),
        port: 0,
        username: "android".to_string(),
        nt_hash: compute_nt_hash(password).unwrap(),
        tls_cert: cert_path,
        tls_key: key_path,
        canvas_mode: CanvasMode::Client,
        fps: 25,
        ..RdpsConfig::default()
    };
    cfg.validate().unwrap();

    let (mut server, reload_handle) = build_rdp_server(
        "127.0.0.1:0".parse().unwrap(),
        &cfg,
        tls,
        SessionSourceConfig::Mock {
            logical_width: 1080,
            logical_height: 2400,
            fps: 25,
        },
    )
    .unwrap();
    // Verify live reload of customizable "三大金刚" shortcuts succeeds without error.
    let mut updated_cfg = cfg.clone();
    updated_cfg.shortcut_back = "Alt+Left".to_string();
    updated_cfg.shortcut_home = "Ctrl+Alt+H".to_string();
    updated_cfg.shortcut_recents = "Ctrl+Alt+Tab".to_string();
    reload_handle.reload_from_config(&updated_cfg).unwrap();
    let handle = server.handle().clone();

    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();

    let client_flow = async {
        // Wait until listener binds ephemeral port.
        let listen_addr = loop {
            if let Ok(Some(addr)) = handle.local_addr().await {
                break addr;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        };

        // 1. Legacy TLS-only client (no CredSSP/NLA) MUST be rejected at X.224 negotiation.
        let no_nla_res = attempt_rdp_handshake(
            listen_addr,
            make_client_config("android", password, None, false),
        )
        .await;
        assert!(
            no_nla_res.is_err(),
            "server must reject TLS-only client without CredSSP/NLA"
        );

        // 2. Wrong password MUST be rejected during CredSSP/NTLMv2 handshake.
        let bad_pw_res = attempt_rdp_handshake(
            listen_addr,
            make_client_config("android", "WrongPassword123!", None, true),
        )
        .await;
        assert!(
            bad_pw_res.is_err(),
            "server must reject wrong NTLMv2 password"
        );

        // 3. Valid password with Windows workstation domain prefix (`DESKTOP-WIN11\android`) MUST succeed
        //    against the stored 32-hex `nt_hash` (`$NTLM$:<hex>`), deliver HidePointer + centered frames,
        //    and handle Fast-Path input + seamless rotation without disconnecting!
        let (mut tls_framed, conn_res) = attempt_rdp_handshake(
            listen_addr,
            make_client_config("android", password, Some("DESKTOP-WIN11"), true),
        )
        .await
        .expect("valid NTLMv2 handshake with Windows domain prefix must succeed");

        let summary = verify_active_session_frames_and_input(&mut tls_framed, &conn_res, true)
            .await
            .expect("active session frame & input verification must succeed");

        assert_eq!(summary.negotiated_width, 1280);
        assert_eq!(summary.negotiated_height, 720);
        assert!(
            summary.saw_default_pointer,
            "expected Fast-Path DefaultPointer (0ms local hardware cursor) update"
        );
        assert!(
            summary.frame_updates >= 3,
            "expected initial + rotated frame updates, got {}",
            summary.frame_updates
        );
        assert!(summary.total_frame_payload_bytes > 1024);

        drop(tls_framed);
        let _ = stop_tx.send(());
    };

    let server_flow = async {
        tokio::select! {
            res = server.run() => res.expect("server.run() exited with error"),
            _ = stop_rx => {}
        }
    };

    tokio::join!(server_flow, client_flow);
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[tokio::test]
#[ignore = "requires live Android rdpsd endpoint in RDPS_LIVE_ADDR"]
async fn live_target_rdp_session_smoke() {
    let addr: SocketAddr = std::env::var("RDPS_LIVE_ADDR")
        .unwrap_or_else(|_| "127.0.0.1:3389".to_string())
        .parse()
        .expect("invalid RDPS_LIVE_ADDR");
    let user = std::env::var("RDPS_LIVE_USER").unwrap_or_else(|_| "android".to_string());
    let pass = std::env::var("RDPS_LIVE_PASS").unwrap_or_else(|_| "EmuRdpPass#2026".to_string());

    // 1. Verify wrong password is rejected by live Android rdpsd NLA
    let bad = attempt_rdp_handshake(
        addr,
        make_client_config(&user, "DefinitelyWrongPass!", Some("WIN11-CLIENT"), true),
    )
    .await;
    assert!(
        bad.is_err(),
        "live Android rdpsd must reject wrong password"
    );

    // 2. Authenticate with Windows domain prefix + valid password, verify live Android screen frames + input injection
    let (mut tls_framed, conn_res) = attempt_rdp_handshake(
        addr,
        make_client_config(&user, &pass, Some("WIN11-CLIENT"), true),
    )
    .await
    .expect("live Android rdpsd NLA handshake failed");

    let summary = verify_active_session_frames_and_input(&mut tls_framed, &conn_res, false)
        .await
        .expect("live Android session stream & input verification failed");

    println!("LIVE ANDROID RDP SESSION SUMMARY: {summary:?}");
    assert_eq!(summary.negotiated_width, 1280);
    assert_eq!(summary.negotiated_height, 720);
    assert!(summary.saw_default_pointer);
    assert!(
        summary.frame_updates >= 2,
        "expected live Android screen capture frames, got {summary:?}"
    );
    assert!(summary.total_frame_payload_bytes > 1000);
}

#[derive(Debug, Default)]
struct EgfxSpyState {
    negotiated_cap: Option<EgfxCapabilitySet>,
    resets: Vec<(u32, u32)>,
    surfaces_created: Vec<(u16, u16, u16)>,
    surfaces_mapped: Vec<(u16, u32, u32)>,
    solid_fills: usize,
    surface_blits: Vec<(u16, u16, u16, u16)>,
    latest_surface_dims: (u16, u16),
    awaiting_fresh_idr: bool,
    broken_gop_frames: usize,
    non_annex_b_packets: usize,
    avc_packets_received: usize,
    idr_packets_received: usize,
    p_packets_received: usize,
    avc420_bitmap_callbacks: usize,
    completed_frames: usize,
    total_h264_bytes: usize,
    first_idr_bytes: usize,
    first_idr_at: Option<Instant>,
}

struct SpyEgfxClientHandler {
    state: Arc<Mutex<EgfxSpyState>>,
}

impl EgfxClientHandler for SpyEgfxClientHandler {
    fn on_capabilities_confirmed(&mut self, caps: &EgfxCapabilitySet) {
        self.state.lock().unwrap().negotiated_cap = Some(caps.clone());
    }

    fn on_reset_graphics(&mut self, width: u32, height: u32) {
        let mut st = self.state.lock().unwrap();
        st.resets.push((width, height));
        st.awaiting_fresh_idr = true;
    }

    fn on_surface_created(&mut self, surface: &EgfxSurface) {
        let mut st = self.state.lock().unwrap();
        st.surfaces_created
            .push((surface.id, surface.width, surface.height));
        st.latest_surface_dims = (surface.width, surface.height);
        st.awaiting_fresh_idr = true;
    }

    fn on_surface_mapped(&mut self, surface_id: u16, origin_x: u32, origin_y: u32) {
        self.state
            .lock()
            .unwrap()
            .surfaces_mapped
            .push((surface_id, origin_x, origin_y));
    }

    fn on_solid_fill(&mut self, _pdu: &SolidFillPdu) {
        self.state.lock().unwrap().solid_fills += 1;
    }

    fn on_surface_to_surface(&mut self, pdu: &SurfaceToSurfacePdu) {
        if let Some(pt) = pdu.destination_points.first() {
            self.state.lock().unwrap().surface_blits.push((
                pdu.source_surface_id,
                pdu.destination_surface_id,
                pt.x,
                pt.y,
            ));
        }
    }

    fn on_bitmap_updated(&mut self, update: &EgfxBitmapUpdate) {
        if update.codec_id == Codec1Type::Avc420 {
            self.state.lock().unwrap().avc420_bitmap_callbacks += 1;
        }
    }

    fn on_frame_complete(&mut self, _frame_id: u32) {
        self.state.lock().unwrap().completed_frames += 1;
    }
}

struct SpyAvc420Decoder {
    state: Arc<Mutex<EgfxSpyState>>,
}

impl SpyAvc420Decoder {
    fn has_annex_b_start_code(data: &[u8]) -> bool {
        data.starts_with(&[0x00, 0x00, 0x00, 0x01]) || data.starts_with(&[0x00, 0x00, 0x01])
    }
}

impl H264Decoder for SpyAvc420Decoder {
    fn decode(&mut self, data: &[u8]) -> DecoderResult<ironrdp_egfx::decode::DecodedFrame> {
        Ok(self.decode_yuv420(data)?.to_rgba())
    }

    fn decode_yuv420(&mut self, data: &[u8]) -> DecoderResult<Yuv420Frame> {
        let (w, h) = {
            let mut st = self.state.lock().unwrap();
            if !Self::has_annex_b_start_code(data) {
                st.non_annex_b_packets += 1;
                return Err(DecoderError::msg(
                    "expected Annex-B start code in AVC420 stream",
                ));
            }
            let is_complete_idr = inspect_annex_b(data).is_complete_idr();
            if st.awaiting_fresh_idr {
                if !is_complete_idr {
                    st.broken_gop_frames += 1;
                } else {
                    st.awaiting_fresh_idr = false;
                }
            }
            st.avc_packets_received += 1;
            st.total_h264_bytes += data.len();
            if is_complete_idr {
                st.idr_packets_received += 1;
                if st.first_idr_at.is_none() {
                    st.first_idr_at = Some(Instant::now());
                    st.first_idr_bytes = data.len();
                }
            } else {
                st.p_packets_received += 1;
            }
            let dims = st.latest_surface_dims;
            (dims.0.max(16), dims.1.max(16))
        };

        let lw = usize::from(w);
        let lh = usize::from(h);
        let cw = usize::from(w.div_ceil(2));
        let ch = usize::from(h.div_ceil(2));
        Yuv420Frame::new(
            w,
            h,
            vec![64u8; lw * lh],
            lw,
            vec![128u8; cw * ch],
            vec![128u8; cw * ch],
            cw,
        )
    }

    fn supports_yuv420(&self) -> bool {
        true
    }

    fn reset(&mut self) {
        self.state.lock().unwrap().awaiting_fresh_idr = true;
    }
}

async fn attempt_egfx_rdp_handshake(
    addr: SocketAddr,
    mut cfg: Config,
) -> anyhow::Result<(
    TokioFramed<ironrdp_tls::TlsStream<TcpStream>>,
    ironrdp_connector::ConnectionResult,
    Arc<Mutex<EgfxSpyState>>,
)> {
    cfg.support_dyn_vc_gfx_protocol = true;
    let spy = Arc::new(Mutex::new(EgfxSpyState {
        awaiting_fresh_idr: true,
        ..EgfxSpyState::default()
    }));
    let egfx_client = GraphicsPipelineClient::new(
        Box::new(SpyEgfxClientHandler { state: spy.clone() }),
        Some(Box::new(SpyAvc420Decoder { state: spy.clone() })),
    );
    let drdynvc = DrdynvcClient::new().with_dynamic_channel(egfx_client);

    let tcp = TcpStream::connect(addr).await?;
    let client_addr = tcp.local_addr()?;
    let mut framed = TokioFramed::new(tcp);
    let mut connector = ClientConnector::new(cfg, client_addr).with_static_channel(drdynvc);

    let should_upgrade = ironrdp_tokio::connect_begin(&mut framed, &mut connector).await?;
    let tcp_stream = framed.into_inner_no_leftover();
    let (tls_stream, server_cert) = ironrdp_tls::upgrade(tcp_stream, "localhost").await?;
    let server_pub_key = ironrdp_tls::extract_tls_server_public_key(&server_cert)
        .ok_or_else(|| anyhow::anyhow!("missing TLS server public key"))?
        .to_vec();

    let upgraded = ironrdp_tokio::mark_as_upgraded(should_upgrade, &mut connector);
    let mut tls_framed = TokioFramed::new(tls_stream);
    let outcome = ironrdp_tokio::connect_finalize(
        upgraded,
        connector,
        &mut tls_framed,
        &mut NoopNetworkClient,
        ServerName::new("localhost"),
        server_pub_key,
        None,
    )
    .await?;

    match outcome {
        ConnectionOutcome::Connected(res) => Ok((tls_framed, res, spy)),
        ConnectionOutcome::Redirected(_) => anyhow::bail!("unexpected server redirection"),
    }
}

async fn process_egfx_session_pdu(
    tls_framed: &mut TokioFramed<ironrdp_tls::TlsStream<TcpStream>>,
    conn_res: &mut ironrdp_connector::ConnectionResult,
    saw_default_pointer: &mut bool,
    action: Action,
    bytes: &[u8],
) -> anyhow::Result<()> {
    match action {
        Action::FastPath => {
            let mut cursor = ReadCursor::new(bytes);
            let _hdr: FastPathHeader = decode_cursor(&mut cursor)?;
            let upd: FastPathUpdatePdu<'_> = decode_cursor(&mut cursor)?;
            if upd.update_code == UpdateCode::DefaultPointer {
                *saw_default_pointer = true;
            }
        }
        Action::X224 => {
            if let Ok(ctx) = mcs::decode_send_data_indication(bytes)
                && let Some(svc) = conn_res
                    .static_channels
                    .get_by_channel_id_mut(ctx.channel_id)
            {
                let responses = svc.process(ctx.user_data)?;
                if !responses.is_empty() {
                    let encoded = client_encode_svc_messages(
                        responses,
                        ctx.channel_id,
                        conn_res.user_channel_id,
                    )?;
                    tls_framed.write_all(&encoded).await?;
                }
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn e2e_egfx_avc420_h264_stream_and_seamless_rotation() {
    let tmp_dir = std::env::temp_dir().join(format!("rdps-egfx-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    let cert_path = tmp_dir.join("cert.pem");
    let key_path = tmp_dir.join("key.pem");
    let tls = ServerTlsIdentity::load_or_generate(&cert_path, &key_path).unwrap();

    let password = "M2EgfxPassword#2026";
    let cfg = RdpsConfig {
        bind_addr: "127.0.0.1".to_string(),
        port: 0,
        username: "android".to_string(),
        nt_hash: compute_nt_hash(password).unwrap(),
        tls_cert: cert_path,
        tls_key: key_path,
        canvas_mode: CanvasMode::Client,
        fps: 30,
        ..RdpsConfig::default()
    };
    cfg.validate().unwrap();

    let (mut server, _reload_handle) = build_rdp_server(
        "127.0.0.1:0".parse().unwrap(),
        &cfg,
        tls,
        SessionSourceConfig::Mock {
            logical_width: 1080,
            logical_height: 2400,
            fps: 30,
        },
    )
    .unwrap();
    let handle = server.handle().clone();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();

    let client_flow = async {
        let listen_addr = loop {
            if let Ok(Some(addr)) = handle.local_addr().await {
                break addr;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        };

        let (mut tls_framed, mut conn_res, spy) = attempt_egfx_rdp_handshake(
            listen_addr,
            make_client_config("android", password, Some("WIN11-MSTSC"), true),
        )
        .await
        .expect("EGFX NLA handshake must succeed");

        let mut saw_default_pointer = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
        while tokio::time::Instant::now() < deadline {
            {
                let st = spy.lock().unwrap();
                if saw_default_pointer && st.avc_packets_received >= 3 && st.p_packets_received >= 2
                {
                    break;
                }
            }
            let (action, bytes) =
                tokio::time::timeout(Duration::from_secs(3), tls_framed.read_pdu())
                    .await
                    .expect("timed out waiting for initial EGFX AVC420 frames")
                    .expect("PDU read failed");
            process_egfx_session_pdu(
                &mut tls_framed,
                &mut conn_res,
                &mut saw_default_pointer,
                action,
                &bytes,
            )
            .await
            .unwrap();
        }

        // Verify unified single-surface (0, 0) EGFX V10.7 topology matching `DemandActivePdu`
        // (`1280x720`): SurfaceFlinger composites Display 0 centered inside `(1280, 720)` on GPU
        // so Windows `mstsc.exe` DXVA `OPWindowClass` and `IHWindowClass` align 1:1.
        {
            let st = spy.lock().unwrap();
            assert!(
                saw_default_pointer,
                "expected DefaultPointer Fast-Path update"
            );
            assert!(
                matches!(st.negotiated_cap, Some(EgfxCapabilitySet::V10_7 { .. })),
                "expected V10_7 EGFX negotiation matching Windows 11 mstsc.exe, got {:?}",
                st.negotiated_cap
            );
            assert_eq!(st.resets.first().copied(), Some((1280, 720)));
            assert!(
                st.surfaces_created
                    .iter()
                    .any(|&(_, w, h)| (w, h) == (1280, 720)),
                "expected unified 1280x720 AVC420 surface, got {:?}",
                st.surfaces_created
            );
            assert!(
                st.surfaces_mapped.iter().any(|&(_, x, y)| (x, y) == (0, 0)),
                "expected video surface directly mapped to output at (0, 0) for DXVA rendering, got {:?}",
                st.surfaces_mapped
            );
            assert!(
                st.surface_blits.is_empty(),
                "must NOT use offscreen 2D SurfaceToSurface copy on DXVA AVC420 surface"
            );
            assert!(st.idr_packets_received >= 1);
            assert!(st.p_packets_received >= 2);
            assert_eq!(st.broken_gop_frames, 0, "GOP integrity violated on startup");
            assert_eq!(st.non_annex_b_packets, 0);
        }

        // Trigger seamless rotation via `Ctrl+Alt+Shift+R`!
        let rotate_events = vec![
            FastPathInputEvent::KeyboardEvent(KeyboardFlags::empty(), 0x1D), // LCtrl
            FastPathInputEvent::KeyboardEvent(KeyboardFlags::empty(), 0x38), // LAlt
            FastPathInputEvent::KeyboardEvent(KeyboardFlags::empty(), 0x2A), // LShift
            FastPathInputEvent::KeyboardEvent(KeyboardFlags::empty(), 0x13), // R
            FastPathInputEvent::KeyboardEvent(KeyboardFlags::RELEASE, 0x13),
            FastPathInputEvent::KeyboardEvent(KeyboardFlags::RELEASE, 0x2A),
            FastPathInputEvent::KeyboardEvent(KeyboardFlags::RELEASE, 0x38),
            FastPathInputEvent::KeyboardEvent(KeyboardFlags::RELEASE, 0x1D),
        ];
        let encoded_rotate = encode_vec(&FastPathInput::new(rotate_events).unwrap()).unwrap();
        tls_framed.write_all(&encoded_rotate).await.unwrap();

        let rot_deadline = tokio::time::Instant::now() + Duration::from_secs(6);
        while tokio::time::Instant::now() < rot_deadline {
            {
                let st = spy.lock().unwrap();
                if st.idr_packets_received >= 2 && st.avc_packets_received >= 5 {
                    break;
                }
            }
            let (action, bytes) =
                tokio::time::timeout(Duration::from_secs(3), tls_framed.read_pdu())
                    .await
                    .expect("timed out waiting for rotated EGFX AVC420 frames")
                    .expect("PDU read failed");
            process_egfx_session_pdu(
                &mut tls_framed,
                &mut conn_res,
                &mut saw_default_pointer,
                action,
                &bytes,
            )
            .await
            .unwrap();
        }

        {
            let st = spy.lock().unwrap();
            assert!(
                st.idr_packets_received >= 2,
                "expected fresh SPS+PPS+IDR after rotation inside existing 1280x720 canvas, got {:?}",
                *st
            );
            assert_eq!(
                st.broken_gop_frames, 0,
                "zero broken GOP frames allowed across seamless rotation"
            );
            assert!(st.avc420_bitmap_callbacks >= 5);
        }

        drop(tls_framed);
        let _ = stop_tx.send(());
    };

    let server_flow = async {
        tokio::select! {
            res = server.run() => res.expect("server.run() exited with error"),
            _ = stop_rx => {}
        }
    };

    tokio::join!(server_flow, client_flow);
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[tokio::test]
async fn e2e_device_canvas_mode_tight_window_and_resize_on_rotation() {
    let tmp_dir = std::env::temp_dir().join(format!("rdps-devcanvas-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    let cert_path = tmp_dir.join("cert.pem");
    let key_path = tmp_dir.join("key.pem");
    let tls = ServerTlsIdentity::load_or_generate(&cert_path, &key_path).unwrap();

    let password = "M2DeviceCanvas#2026";
    let cfg = RdpsConfig {
        bind_addr: "127.0.0.1".to_string(),
        port: 0,
        username: "android".to_string(),
        nt_hash: compute_nt_hash(password).unwrap(),
        tls_cert: cert_path,
        tls_key: key_path,
        canvas_mode: CanvasMode::Device,
        fps: 30,
        ..RdpsConfig::default()
    };
    cfg.validate().unwrap();

    let (mut server, _reload_handle) = build_rdp_server(
        "127.0.0.1:0".parse().unwrap(),
        &cfg,
        tls,
        SessionSourceConfig::Mock {
            logical_width: 1080,
            logical_height: 2400,
            fps: 30,
        },
    )
    .unwrap();
    let handle = server.handle().clone();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();

    let client_flow = async {
        let listen_addr = loop {
            if let Ok(Some(addr)) = handle.local_addr().await {
                break addr;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        };

        let (mut tls_framed, mut conn_res, spy) = attempt_egfx_rdp_handshake(
            listen_addr,
            make_client_config("android", password, Some("WIN11-MSTSC"), true),
        )
        .await
        .expect("Device-canvas EGFX NLA handshake must succeed");

        let mut saw_default_pointer = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
        while tokio::time::Instant::now() < deadline {
            if saw_default_pointer && spy.lock().unwrap().avc_packets_received >= 2 {
                break;
            }
            let (action, bytes) =
                tokio::time::timeout(Duration::from_secs(3), tls_framed.read_pdu())
                    .await
                    .unwrap()
                    .unwrap();
            process_egfx_session_pdu(
                &mut tls_framed,
                &mut conn_res,
                &mut saw_default_pointer,
                action,
                &bytes,
            )
            .await
            .unwrap();
        }

        // In `canvas_mode = "device"`, EGFX ResetGraphics MUST size the desktop tightly to 864x1920
        // (for 1080x2400 on a 1280x720 client -> 16px-aligned 0.450 ratio, single 1:1 surface at (0, 0)).
        {
            let st = spy.lock().unwrap();
            assert_eq!(st.resets.first().copied(), Some((864, 1920)));
            assert_eq!(
                st.surfaces_created.first().map(|s| (s.1, s.2)),
                Some((864, 1920))
            );
            assert!(
                st.surface_blits.is_empty(),
                "single 1:1 surface needs no blit"
            );
        }

        // Rotate to landscape -> ResetGraphics MUST resize desktop output to 1920x864!
        let rotate_events = vec![
            FastPathInputEvent::KeyboardEvent(KeyboardFlags::empty(), 0x1D),
            FastPathInputEvent::KeyboardEvent(KeyboardFlags::empty(), 0x38),
            FastPathInputEvent::KeyboardEvent(KeyboardFlags::empty(), 0x2A),
            FastPathInputEvent::KeyboardEvent(KeyboardFlags::empty(), 0x13),
            FastPathInputEvent::KeyboardEvent(KeyboardFlags::RELEASE, 0x13),
            FastPathInputEvent::KeyboardEvent(KeyboardFlags::RELEASE, 0x2A),
            FastPathInputEvent::KeyboardEvent(KeyboardFlags::RELEASE, 0x38),
            FastPathInputEvent::KeyboardEvent(KeyboardFlags::RELEASE, 0x1D),
        ];
        let encoded_rotate = encode_vec(&FastPathInput::new(rotate_events).unwrap()).unwrap();
        tls_framed.write_all(&encoded_rotate).await.unwrap();

        let rot_deadline = tokio::time::Instant::now() + Duration::from_secs(6);
        while tokio::time::Instant::now() < rot_deadline {
            {
                let st = spy.lock().unwrap();
                if st.resets.contains(&(1920, 864)) && st.idr_packets_received >= 2 {
                    break;
                }
            }
            let (action, bytes) =
                tokio::time::timeout(Duration::from_secs(3), tls_framed.read_pdu())
                    .await
                    .unwrap()
                    .unwrap();
            process_egfx_session_pdu(
                &mut tls_framed,
                &mut conn_res,
                &mut saw_default_pointer,
                action,
                &bytes,
            )
            .await
            .unwrap();
        }

        {
            let st = spy.lock().unwrap();
            assert!(st.resets.contains(&(1920, 864)));
            assert_eq!(st.broken_gop_frames, 0);
        }

        drop(tls_framed);
        let _ = stop_tx.send(());
    };

    let server_flow = async {
        tokio::select! {
            res = server.run() => res.expect("server.run() exited with error"),
            _ = stop_rx => {}
        }
    };

    tokio::join!(server_flow, client_flow);
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[tokio::test]
#[ignore = "requires live Android rdpsd endpoint in RDPS_LIVE_ADDR"]
async fn live_target_egfx_avc420_smoke() {
    let addr: SocketAddr = std::env::var("RDPS_LIVE_ADDR")
        .unwrap_or_else(|_| "127.0.0.1:3389".to_string())
        .parse()
        .expect("invalid RDPS_LIVE_ADDR");
    let user = std::env::var("RDPS_LIVE_USER").unwrap_or_else(|_| "android".to_string());
    let pass = std::env::var("RDPS_LIVE_PASS").unwrap_or_else(|_| "EmuRdpPass#2026".to_string());

    let t_connect = Instant::now();
    let (mut tls_framed, mut conn_res, spy) = attempt_egfx_rdp_handshake(
        addr,
        make_client_config(&user, &pass, Some("WIN11-MSTSC"), true),
    )
    .await
    .expect("live Android rdpsd EGFX NLA handshake failed");
    let nla_ms = t_connect.elapsed().as_millis();
    let t_post_nla = Instant::now();

    let mut saw_default_pointer = false;

    // 1. Wait for EGFX V10.7 negotiation + first GPU->MediaCodec H.264 IDR frame.
    let first_idr_deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    while tokio::time::Instant::now() < first_idr_deadline {
        if spy.lock().unwrap().idr_packets_received >= 1 && saw_default_pointer {
            break;
        }
        let (action, bytes) = tokio::time::timeout(Duration::from_secs(4), tls_framed.read_pdu())
            .await
            .expect("timed out waiting for first GPU H.264 IDR frame")
            .expect("PDU read failed");
        process_egfx_session_pdu(
            &mut tls_framed,
            &mut conn_res,
            &mut saw_default_pointer,
            action,
            &bytes,
        )
        .await
        .unwrap();
    }

    let first_idr_latency_ms = spy
        .lock()
        .unwrap()
        .first_idr_at
        .map(|t| t.saturating_duration_since(t_post_nla).as_millis())
        .unwrap_or(9999);

    // 2. Drive 2.0s of active Android UI interaction (pointer swipe + Home + Back) so SurfaceFlinger
    //    composites live GPU motion directly into MediaCodec's DMA-BUF InputSurface!
    let stream_start = Instant::now();
    let stream_window = Duration::from_millis(2000);
    let mut step: u16 = 0;
    let mut next_gesture_at = tokio::time::Instant::now();

    while stream_start.elapsed() < stream_window {
        if tokio::time::Instant::now() >= next_gesture_at {
            let y_pos = 520u16.saturating_sub((step % 8) * 35);
            let mut gesture = Vec::new();
            if step.is_multiple_of(8) {
                gesture.push(FastPathInputEvent::MouseEvent(MousePdu {
                    flags: PointerFlags::LEFT_BUTTON | PointerFlags::DOWN,
                    number_of_wheel_rotation_units: 0,
                    x_position: 640,
                    y_position: 520,
                }));
            } else if step % 8 == 7 {
                gesture.push(FastPathInputEvent::MouseEvent(MousePdu {
                    flags: PointerFlags::LEFT_BUTTON,
                    number_of_wheel_rotation_units: 0,
                    x_position: 640,
                    y_position: y_pos,
                }));
                // Trigger Home (`Ctrl+Alt+H`) or Back (`Esc`) to exercise "三大金刚" shortcuts & UI motion
                if step == 7 {
                    gesture.extend([
                        FastPathInputEvent::KeyboardEvent(KeyboardFlags::empty(), 0x1D),
                        FastPathInputEvent::KeyboardEvent(KeyboardFlags::empty(), 0x38),
                        FastPathInputEvent::KeyboardEvent(KeyboardFlags::empty(), 0x23), // H
                        FastPathInputEvent::KeyboardEvent(KeyboardFlags::RELEASE, 0x23),
                        FastPathInputEvent::KeyboardEvent(KeyboardFlags::RELEASE, 0x38),
                        FastPathInputEvent::KeyboardEvent(KeyboardFlags::RELEASE, 0x1D),
                    ]);
                } else {
                    gesture.extend([
                        FastPathInputEvent::KeyboardEvent(KeyboardFlags::empty(), 0x01), // Esc -> Back
                        FastPathInputEvent::KeyboardEvent(KeyboardFlags::RELEASE, 0x01),
                    ]);
                }
            } else if step == 3 {
                // Trigger real Android rotation (`Ctrl+Alt+Shift+R`) even while Launcher3 is foreground!
                gesture.extend([
                    FastPathInputEvent::KeyboardEvent(KeyboardFlags::empty(), 0x1D),
                    FastPathInputEvent::KeyboardEvent(KeyboardFlags::empty(), 0x38),
                    FastPathInputEvent::KeyboardEvent(KeyboardFlags::empty(), 0x2A),
                    FastPathInputEvent::KeyboardEvent(KeyboardFlags::empty(), 0x13),
                    FastPathInputEvent::KeyboardEvent(KeyboardFlags::RELEASE, 0x13),
                    FastPathInputEvent::KeyboardEvent(KeyboardFlags::RELEASE, 0x2A),
                    FastPathInputEvent::KeyboardEvent(KeyboardFlags::RELEASE, 0x38),
                    FastPathInputEvent::KeyboardEvent(KeyboardFlags::RELEASE, 0x1D),
                ]);
            } else {
                gesture.push(FastPathInputEvent::MouseEvent(MousePdu {
                    flags: PointerFlags::MOVE,
                    number_of_wheel_rotation_units: 0,
                    x_position: 640,
                    y_position: y_pos,
                }));
            }
            let encoded = encode_vec(&FastPathInput::new(gesture).unwrap()).unwrap();
            tls_framed.write_all(&encoded).await.unwrap();
            step += 1;
            next_gesture_at = tokio::time::Instant::now() + Duration::from_millis(90);
        }

        match tokio::time::timeout(Duration::from_millis(80), tls_framed.read_pdu()).await {
            Ok(Ok((action, bytes))) => {
                process_egfx_session_pdu(
                    &mut tls_framed,
                    &mut conn_res,
                    &mut saw_default_pointer,
                    action,
                    &bytes,
                )
                .await
                .unwrap();
            }
            Ok(Err(err)) => panic!("live EGFX session closed unexpectedly: {err}"),
            Err(_) => {}
        }
    }

    let total_stream_secs = t_post_nla.elapsed().as_secs_f64();
    let st = spy.lock().unwrap();
    let avg_fps = (st.avc_packets_received as f64) / total_stream_secs.max(0.1);
    let avg_kbps = ((st.total_h264_bytes as f64) * 8.0 / 1000.0) / total_stream_secs.max(0.1);
    let avg_frame_bytes = st
        .total_h264_bytes
        .checked_div(st.avc_packets_received)
        .unwrap_or(0);

    println!(
        "LIVE ANDROID GPU->MEDIACODEC->RDPGFX AVC420 BENCHMARK:\n\
         - TLS+CredSSP/NLA handshake : {nla_ms} ms\n\
         - Post-NLA to 1st H.264 IDR : {first_idr_latency_ms} ms\n\
         - Negotiated EGFX version   : {:?}\n\
         - Surface & mapping         : created={:?}, mapped={:?}\n\
         - H.264 frames delivered    : {} total ({} IDR, {} P-frames) in {:.2}s ({:.1} FPS)\n\
         - H.264 payload stats       : 1st IDR={} B, avg frame={} B, total={} B ({:.1} kbps)\n\
         - GOP integrity             : broken_gop_frames={}, non_annex_b={}",
        st.negotiated_cap,
        st.surfaces_created,
        st.surfaces_mapped,
        st.avc_packets_received,
        st.idr_packets_received,
        st.p_packets_received,
        total_stream_secs,
        avg_fps,
        st.first_idr_bytes,
        avg_frame_bytes,
        st.total_h264_bytes,
        avg_kbps,
        st.broken_gop_frames,
        st.non_annex_b_packets,
    );

    assert!(saw_default_pointer);
    assert!(matches!(
        st.negotiated_cap,
        Some(EgfxCapabilitySet::V10_7 { .. })
    ));
    assert!(st.idr_packets_received >= 1);
    assert!(
        st.avc_packets_received >= 5,
        "expected active GPU->MediaCodec H.264 stream frames, got {:?}",
        *st
    );
    assert_eq!(st.broken_gop_frames, 0);
    assert_eq!(st.non_annex_b_packets, 0);
}

#[derive(Debug)]
struct TestClientClipBackend {
    client_text_to_send: String,
    actions: Arc<Mutex<Vec<ClipboardMessage>>>,
    received_text: Arc<Mutex<Option<String>>>,
}

impl_as_any!(TestClientClipBackend);

impl CliprdrBackend for TestClientClipBackend {
    fn temporary_directory(&self) -> &str {
        "."
    }

    fn client_capabilities(&self) -> ClipboardGeneralCapabilityFlags {
        ClipboardGeneralCapabilityFlags::USE_LONG_FORMAT_NAMES
    }

    fn on_ready(&mut self) {}

    fn on_request_format_list(&mut self) {
        self.actions
            .lock()
            .unwrap()
            .push(ClipboardMessage::SendInitiateCopy(vec![
                ClipboardFormat::new(ClipboardFormatId::CF_UNICODETEXT),
            ]));
    }

    fn on_process_negotiated_capabilities(
        &mut self,
        _capabilities: ClipboardGeneralCapabilityFlags,
    ) {
    }

    fn on_remote_copy(&mut self, available_formats: &[ClipboardFormat]) {
        if available_formats
            .iter()
            .any(|f| f.id == ClipboardFormatId::CF_UNICODETEXT)
        {
            self.actions
                .lock()
                .unwrap()
                .push(ClipboardMessage::SendInitiatePaste(
                    ClipboardFormatId::CF_UNICODETEXT,
                ));
        }
    }

    fn on_format_data_request(&mut self, request: FormatDataRequest) {
        let resp = if request.format == ClipboardFormatId::CF_UNICODETEXT {
            FormatDataResponse::new_unicode_string(&self.client_text_to_send).into_owned()
        } else {
            FormatDataResponse::new_error().into_owned()
        };
        self.actions
            .lock()
            .unwrap()
            .push(ClipboardMessage::SendFormatData(resp));
    }

    fn on_format_data_response(&mut self, response: FormatDataResponse<'_>) {
        if !response.is_error()
            && let Ok(text) = response.to_unicode_string()
        {
            *self.received_text.lock().unwrap() = Some(text);
        }
    }

    fn on_file_contents_request(&mut self, _request: FileContentsRequest) {}
    fn on_file_contents_response(&mut self, _response: FileContentsResponse<'_>) {}
    fn on_lock(&mut self, _data_id: LockDataId) {}
    fn on_unlock(&mut self, _data_id: LockDataId) {}
}

#[tokio::test]
async fn e2e_bidirectional_cliprdr_unicode_sync() {
    let tmp_dir = std::env::temp_dir().join(format!("rdps-clip-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    let cert_path = tmp_dir.join("cert.pem");
    let key_path = tmp_dir.join("key.pem");
    let tls = ServerTlsIdentity::load_or_generate(&cert_path, &key_path).unwrap();

    let password = "ClipRdrTest#2026";
    let cfg = RdpsConfig {
        bind_addr: "127.0.0.1".to_string(),
        port: 0,
        username: "android".to_string(),
        nt_hash: compute_nt_hash(password).unwrap(),
        tls_cert: cert_path,
        tls_key: key_path,
        canvas_mode: CanvasMode::Device,
        ..RdpsConfig::default()
    };
    cfg.validate().unwrap();

    let (mut server, _reload) = build_rdp_server(
        "127.0.0.1:0".parse().unwrap(),
        &cfg,
        tls,
        SessionSourceConfig::Mock {
            logical_width: 1080,
            logical_height: 2400,
            fps: 10,
        },
    )
    .unwrap();
    let handle = server.handle().clone();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();

    let client_flow = async {
        let listen_addr = loop {
            if let Ok(Some(addr)) = handle.local_addr().await {
                break addr;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        };

        let actions = Arc::new(Mutex::new(Vec::<ClipboardMessage>::new()));
        let received_text = Arc::new(Mutex::new(None::<String>));
        let backend = TestClientClipBackend {
            client_text_to_send: "__MOCK_ANDROID_COPY__:你好安卓\r\nClipboard Sync OK".to_string(),
            actions: actions.clone(),
            received_text: received_text.clone(),
        };

        let stream = TcpStream::connect(listen_addr).await.unwrap();
        let client_addr = stream.local_addr().unwrap();
        let mut framed = TokioFramed::new(stream);
        let mut connector = ClientConnector::new(
            make_client_config("android", password, Some("WIN11-CLIP"), true),
            client_addr,
        )
        .with_static_channel(CliprdrClient::new(Box::new(backend)));

        let should_upgrade = ironrdp_tokio::connect_begin(&mut framed, &mut connector)
            .await
            .unwrap();
        let tcp_stream = framed.into_inner_no_leftover();
        let (tls_stream, server_cert) =
            ironrdp_tls::upgrade(tcp_stream, "localhost").await.unwrap();
        let server_pub_key = ironrdp_tls::extract_tls_server_public_key(&server_cert)
            .unwrap()
            .to_vec();
        let upgraded = ironrdp_tokio::mark_as_upgraded(should_upgrade, &mut connector);
        let mut tls_framed = TokioFramed::new(tls_stream);
        let outcome = ironrdp_tokio::connect_finalize(
            upgraded,
            connector,
            &mut tls_framed,
            &mut NoopNetworkClient,
            ServerName::new("localhost"),
            server_pub_key,
            None,
        )
        .await
        .unwrap();
        let mut conn_res = match outcome {
            ConnectionOutcome::Connected(res) => res,
            ConnectionOutcome::Redirected(_) => panic!("unexpected redirect"),
        };

        let clip_chan_id = conn_res
            .static_channels
            .get_channel_id_by_type::<CliprdrClient>()
            .expect("CLIPRDR static channel must be negotiated");

        let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
        while tokio::time::Instant::now() < deadline {
            if received_text.lock().unwrap().is_some() {
                break;
            }
            // Drain any outgoing CLIPRDR client messages queued by backend callbacks.
            let queued: Vec<ClipboardMessage> = std::mem::take(&mut *actions.lock().unwrap());
            for msg in queued {
                let clip = conn_res
                    .static_channels
                    .get_by_type_mut::<CliprdrClient>()
                    .unwrap()
                    .channel_processor_downcast_mut::<CliprdrClient>()
                    .unwrap();
                let svcs = match msg {
                    ClipboardMessage::SendInitiateCopy(fmts) => clip.initiate_copy(&fmts).unwrap(),
                    ClipboardMessage::SendInitiatePaste(fmt) => clip.initiate_paste(fmt).unwrap(),
                    ClipboardMessage::SendFormatData(data) => {
                        clip.submit_format_data(data).unwrap()
                    }
                    _ => continue,
                };
                let msgs: Vec<_> = svcs.into();
                if !msgs.is_empty() {
                    let encoded =
                        client_encode_svc_messages(msgs, clip_chan_id, conn_res.user_channel_id)
                            .unwrap();
                    tls_framed.write_all(&encoded).await.unwrap();
                }
            }

            if let Ok(Ok((action, bytes))) =
                tokio::time::timeout(Duration::from_millis(120), tls_framed.read_pdu()).await
                && matches!(action, Action::X224)
                && let Ok(ctx) = mcs::decode_send_data_indication(&bytes)
                && let Some(svc) = conn_res
                    .static_channels
                    .get_by_channel_id_mut(ctx.channel_id)
            {
                let responses = svc.process(ctx.user_data).unwrap();
                if !responses.is_empty() {
                    let encoded = client_encode_svc_messages(
                        responses,
                        ctx.channel_id,
                        conn_res.user_channel_id,
                    )
                    .unwrap();
                    tls_framed.write_all(&encoded).await.unwrap();
                }
            }
        }

        let got = received_text.lock().unwrap().clone();
        assert_eq!(
            got.as_deref(),
            Some("你好安卓\r\nClipboard Sync OK"),
            "expected full bidirectional UTF-16LE Chinese+multiline CLIPRDR round-trip"
        );

        let _ = handle.quit("cliprdr test complete");
        let _ = stop_tx.send(());
    };

    tokio::select! {
        res = server.run() => res.unwrap(),
        _ = async {
            client_flow.await;
            let _ = stop_rx.await;
        } => {}
    }
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[tokio::test]
#[ignore = "requires live Android rdpsd endpoint in RDPS_LIVE_ADDR"]
async fn live_target_cliprdr_smoke() {
    let addr: SocketAddr = std::env::var("RDPS_LIVE_ADDR")
        .expect("set RDPS_LIVE_ADDR")
        .parse()
        .expect("valid socket addr");
    let user = std::env::var("RDPS_LIVE_USER").unwrap_or_else(|_| "android".to_string());
    let pass = std::env::var("RDPS_LIVE_PASS").expect("set RDPS_LIVE_PASS");
    let push_text = std::env::var("RDPS_CLIP_PUSH")
        .unwrap_or_else(|_| "Windows复制测试\r\nAndroid RDPS Clipboard OK".to_string());
    let expect_receive = std::env::var("RDPS_CLIP_EXPECT").ok();

    let actions = Arc::new(Mutex::new(Vec::<ClipboardMessage>::new()));
    let received_text = Arc::new(Mutex::new(None::<String>));
    let backend = TestClientClipBackend {
        client_text_to_send: push_text,
        actions: actions.clone(),
        received_text: received_text.clone(),
    };

    let stream = TcpStream::connect(addr).await.unwrap();
    let client_addr = stream.local_addr().unwrap();
    let mut framed = TokioFramed::new(stream);
    let mut connector = ClientConnector::new(
        make_client_config(&user, &pass, Some("WIN11-CLIP"), true),
        client_addr,
    )
    .with_static_channel(CliprdrClient::new(Box::new(backend)));

    let should_upgrade = ironrdp_tokio::connect_begin(&mut framed, &mut connector)
        .await
        .unwrap();
    let tcp_stream = framed.into_inner_no_leftover();
    let (tls_stream, server_cert) = ironrdp_tls::upgrade(tcp_stream, "localhost").await.unwrap();
    let server_pub_key = ironrdp_tls::extract_tls_server_public_key(&server_cert)
        .unwrap()
        .to_vec();
    let upgraded = ironrdp_tokio::mark_as_upgraded(should_upgrade, &mut connector);
    let mut tls_framed = TokioFramed::new(tls_stream);
    let outcome = ironrdp_tokio::connect_finalize(
        upgraded,
        connector,
        &mut tls_framed,
        &mut NoopNetworkClient,
        ServerName::new("localhost"),
        server_pub_key,
        None,
    )
    .await
    .unwrap();
    let mut conn_res = match outcome {
        ConnectionOutcome::Connected(res) => res,
        ConnectionOutcome::Redirected(_) => panic!("unexpected redirect"),
    };

    let clip_chan_id = conn_res
        .static_channels
        .get_channel_id_by_type::<CliprdrClient>()
        .expect("CLIPRDR channel negotiated on live Android server");

    let wait_secs = if expect_receive.is_some() { 8 } else { 2 };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(wait_secs);
    while tokio::time::Instant::now() < deadline {
        if let Some(expected) = &expect_receive
            && received_text.lock().unwrap().as_deref() == Some(expected.as_str())
        {
            break;
        }
        let queued: Vec<ClipboardMessage> = std::mem::take(&mut *actions.lock().unwrap());
        for msg in queued {
            let clip = conn_res
                .static_channels
                .get_by_type_mut::<CliprdrClient>()
                .unwrap()
                .channel_processor_downcast_mut::<CliprdrClient>()
                .unwrap();
            let svcs = match msg {
                ClipboardMessage::SendInitiateCopy(fmts) => clip.initiate_copy(&fmts).unwrap(),
                ClipboardMessage::SendInitiatePaste(fmt) => clip.initiate_paste(fmt).unwrap(),
                ClipboardMessage::SendFormatData(data) => clip.submit_format_data(data).unwrap(),
                _ => continue,
            };
            let msgs: Vec<_> = svcs.into();
            if !msgs.is_empty() {
                let encoded =
                    client_encode_svc_messages(msgs, clip_chan_id, conn_res.user_channel_id)
                        .unwrap();
                tls_framed.write_all(&encoded).await.unwrap();
            }
        }

        if let Ok(Ok((action, bytes))) =
            tokio::time::timeout(Duration::from_millis(120), tls_framed.read_pdu()).await
            && matches!(action, Action::X224)
            && let Ok(ctx) = mcs::decode_send_data_indication(&bytes)
            && let Some(svc) = conn_res
                .static_channels
                .get_by_channel_id_mut(ctx.channel_id)
        {
            let responses = svc.process(ctx.user_data).unwrap();
            if !responses.is_empty() {
                let encoded =
                    client_encode_svc_messages(responses, ctx.channel_id, conn_res.user_channel_id)
                        .unwrap();
                tls_framed.write_all(&encoded).await.unwrap();
            }
        }
    }

    let got = received_text.lock().unwrap().clone();
    println!("LIVE CLIPRDR SMOKE received from Android: {got:?}");
    if let Some(expected) = expect_receive {
        assert_eq!(got.as_deref(), Some(expected.as_str()));
    }
}

#[derive(Debug, Default)]
struct AudioSpyState {
    waves_received: usize,
    total_pcm_bytes: usize,
    non_zero_waves: usize,
    last_format: Option<(u32, u16, u16)>,
    last_wave_len: usize,
    timestamps: Vec<u32>,
}

#[derive(Debug)]
struct SpyRdpsndClientHandler {
    formats: Vec<AudioFormat>,
    state: Arc<Mutex<AudioSpyState>>,
}

impl SpyRdpsndClientHandler {
    fn new(state: Arc<Mutex<AudioSpyState>>) -> Self {
        Self {
            formats: vec![
                AudioFormat {
                    format: WaveFormat::PCM,
                    n_channels: 2,
                    n_samples_per_sec: 48_000,
                    n_avg_bytes_per_sec: 48_000 * 4,
                    n_block_align: 4,
                    bits_per_sample: 16,
                    data: None,
                },
                AudioFormat {
                    format: WaveFormat::PCM,
                    n_channels: 2,
                    n_samples_per_sec: 44_100,
                    n_avg_bytes_per_sec: 44_100 * 4,
                    n_block_align: 4,
                    bits_per_sample: 16,
                    data: None,
                },
            ],
            state,
        }
    }
}

impl RdpsndClientHandler for SpyRdpsndClientHandler {
    fn get_formats(&self) -> &[AudioFormat] {
        &self.formats
    }

    fn wave(&mut self, format: &AudioFormat, ts: u32, data: Cow<'_, [u8]>) {
        let mut st = self.state.lock().unwrap();
        st.waves_received += 1;
        st.total_pcm_bytes += data.len();
        st.last_wave_len = data.len();
        st.last_format = Some((
            format.n_samples_per_sec,
            format.n_channels,
            format.bits_per_sample,
        ));
        if data.iter().any(|&b| b != 0) {
            st.non_zero_waves += 1;
        }
        st.timestamps.push(ts);
    }

    fn set_volume(&mut self, _volume: VolumePdu) {}
    fn set_pitch(&mut self, _pitch: PitchPdu) {}
    fn close(&mut self) {}
}

#[tokio::test]
async fn e2e_rdpsnd_dvc_audio_pcm_stream_and_live_toggle() {
    let tmp_dir = std::env::temp_dir().join(format!("rdps-audio-dvc-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    let cert_path = tmp_dir.join("cert.pem");
    let key_path = tmp_dir.join("key.pem");
    let tls = ServerTlsIdentity::load_or_generate(&cert_path, &key_path).unwrap();

    let password = "AudioDvcPassword#2026";
    let base_cfg = RdpsConfig {
        bind_addr: "127.0.0.1".to_string(),
        port: 0,
        username: "android".to_string(),
        nt_hash: compute_nt_hash(password).unwrap(),
        tls_cert: cert_path,
        tls_key: key_path,
        audio_enabled: true,
        fps: 30,
        ..RdpsConfig::default()
    };
    base_cfg.validate().unwrap();

    let (mut server, reload_handle) = build_rdp_server(
        "127.0.0.1:0".parse().unwrap(),
        &base_cfg,
        tls,
        SessionSourceConfig::Mock {
            logical_width: 1080,
            logical_height: 2400,
            fps: 30,
        },
    )
    .unwrap();
    let handle = server.handle().clone();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();

    let client_flow = async {
        let listen_addr = loop {
            if let Ok(Some(addr)) = handle.local_addr().await {
                break addr;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        };

        let mut client_cfg = make_client_config("android", password, Some("WIN11-AUDIO"), true);
        client_cfg.audio_playback_mode = Some(AudioPlaybackMode::Client);
        client_cfg.support_dyn_vc_gfx_protocol = true;

        let audio_spy = Arc::new(Mutex::new(AudioSpyState::default()));
        let egfx_spy = Arc::new(Mutex::new(EgfxSpyState {
            awaiting_fresh_idr: true,
            ..EgfxSpyState::default()
        }));
        let egfx_client = GraphicsPipelineClient::new(
            Box::new(SpyEgfxClientHandler {
                state: egfx_spy.clone(),
            }),
            Some(Box::new(SpyAvc420Decoder {
                state: egfx_spy.clone(),
            })),
        );
        let rdpsnd_dvc = RdpsndDvc::new(Box::new(SpyRdpsndClientHandler::new(audio_spy.clone())));
        let drdynvc = DrdynvcClient::new()
            .with_dynamic_channel(egfx_client)
            .with_dynamic_channel(rdpsnd_dvc);

        let tcp = TcpStream::connect(listen_addr).await.unwrap();
        let client_addr = tcp.local_addr().unwrap();
        let mut framed = TokioFramed::new(tcp);
        let mut connector = ClientConnector::new(client_cfg, client_addr)
            .with_static_channel(drdynvc)
            .with_static_channel(RdpsndClient::new(Box::new(SpyRdpsndClientHandler::new(
                audio_spy.clone(),
            ))));

        let should_upgrade = ironrdp_tokio::connect_begin(&mut framed, &mut connector)
            .await
            .unwrap();
        let tcp_stream = framed.into_inner_no_leftover();
        let (tls_stream, server_cert) =
            ironrdp_tls::upgrade(tcp_stream, "localhost").await.unwrap();
        let server_pub_key = ironrdp_tls::extract_tls_server_public_key(&server_cert)
            .unwrap()
            .to_vec();
        let upgraded = ironrdp_tokio::mark_as_upgraded(should_upgrade, &mut connector);
        let mut tls_framed = TokioFramed::new(tls_stream);
        let outcome = ironrdp_tokio::connect_finalize(
            upgraded,
            connector,
            &mut tls_framed,
            &mut NoopNetworkClient,
            ServerName::new("localhost"),
            server_pub_key,
            None,
        )
        .await
        .unwrap();
        let mut conn_res = match outcome {
            ConnectionOutcome::Connected(res) => res,
            ConnectionOutcome::Redirected(_) => panic!("unexpected redirect"),
        };

        // 1. Verify initial 48 kHz 2ch 16-bit PCM wave delivery over AUDIO_PLAYBACK_DVC
        let mut saw_pointer = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            if audio_spy.lock().unwrap().waves_received >= 5 {
                break;
            }
            if let Ok(Ok((action, bytes))) =
                tokio::time::timeout(Duration::from_millis(250), tls_framed.read_pdu()).await
            {
                process_egfx_session_pdu(
                    &mut tls_framed,
                    &mut conn_res,
                    &mut saw_pointer,
                    action,
                    &bytes,
                )
                .await
                .unwrap();
            }
        }
        {
            let st = audio_spy.lock().unwrap();
            assert!(
                st.waves_received >= 5,
                "expected >= 5 RDPSND PCM waves over AUDIO_PLAYBACK_DVC, got {st:?}"
            );
            assert_eq!(st.last_format, Some((48_000, 2, 16)));
            assert_eq!(
                st.last_wave_len, 3840,
                "20ms @ 48kHz stereo 16-bit = 3840 B"
            );
            assert_eq!(st.non_zero_waves, st.waves_received);
        }

        // 2. Live-disable audio_enabled without dropping session -> PCM stream must stop cleanly
        let mut muted_cfg = base_cfg.clone();
        muted_cfg.audio_enabled = false;
        reload_handle.reload_from_config(&muted_cfg).unwrap();

        // Drain any already-queued waves for 150ms
        let drain_until = tokio::time::Instant::now() + Duration::from_millis(150);
        while tokio::time::Instant::now() < drain_until {
            if let Ok(Ok((action, bytes))) =
                tokio::time::timeout(Duration::from_millis(40), tls_framed.read_pdu()).await
            {
                process_egfx_session_pdu(
                    &mut tls_framed,
                    &mut conn_res,
                    &mut saw_pointer,
                    action,
                    &bytes,
                )
                .await
                .unwrap();
            }
        }
        let count_when_muted = audio_spy.lock().unwrap().waves_received;
        let quiet_until = tokio::time::Instant::now() + Duration::from_millis(250);
        while tokio::time::Instant::now() < quiet_until {
            if let Ok(Ok((action, bytes))) =
                tokio::time::timeout(Duration::from_millis(40), tls_framed.read_pdu()).await
            {
                process_egfx_session_pdu(
                    &mut tls_framed,
                    &mut conn_res,
                    &mut saw_pointer,
                    action,
                    &bytes,
                )
                .await
                .unwrap();
            }
        }
        assert_eq!(
            audio_spy.lock().unwrap().waves_received,
            count_when_muted,
            "audio waves must cease immediately once audio_enabled is toggled off"
        );

        // 3. Re-enable audio_enabled mid-session -> PCM stream resumes immediately
        reload_handle.reload_from_config(&base_cfg).unwrap();
        let resume_deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while tokio::time::Instant::now() < resume_deadline {
            if audio_spy.lock().unwrap().waves_received >= count_when_muted + 3 {
                break;
            }
            if let Ok(Ok((action, bytes))) =
                tokio::time::timeout(Duration::from_millis(200), tls_framed.read_pdu()).await
            {
                process_egfx_session_pdu(
                    &mut tls_framed,
                    &mut conn_res,
                    &mut saw_pointer,
                    action,
                    &bytes,
                )
                .await
                .unwrap();
            }
        }
        assert!(
            audio_spy.lock().unwrap().waves_received >= count_when_muted + 3,
            "expected RDPSND waves to resume after toggling audio_enabled back on"
        );

        drop(tls_framed);
        let _ = handle.quit("rdpsnd dvc e2e complete");
        let _ = stop_tx.send(());
    };

    tokio::select! {
        res = server.run() => res.unwrap(),
        _ = async {
            client_flow.await;
            let _ = stop_rx.await;
        } => {}
    }
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[tokio::test]
async fn e2e_rdpsnd_static_channel_fallback() {
    let tmp_dir =
        std::env::temp_dir().join(format!("rdps-audio-static-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    let cert_path = tmp_dir.join("cert.pem");
    let key_path = tmp_dir.join("key.pem");
    let tls = ServerTlsIdentity::load_or_generate(&cert_path, &key_path).unwrap();

    let password = "AudioStaticPass#2026";
    let cfg = RdpsConfig {
        bind_addr: "127.0.0.1".to_string(),
        port: 0,
        username: "android".to_string(),
        nt_hash: compute_nt_hash(password).unwrap(),
        tls_cert: cert_path,
        tls_key: key_path,
        audio_enabled: true,
        fps: 30,
        ..RdpsConfig::default()
    };

    let (mut server, _reload_handle) = build_rdp_server(
        "127.0.0.1:0".parse().unwrap(),
        &cfg,
        tls,
        SessionSourceConfig::Mock {
            logical_width: 1080,
            logical_height: 2400,
            fps: 30,
        },
    )
    .unwrap();
    let handle = server.handle().clone();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();

    let client_flow = async {
        let listen_addr = loop {
            if let Ok(Some(addr)) = handle.local_addr().await {
                break addr;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        };

        // Connect WITHOUT DRDYNVC -> server must automatically fall back to static `RDPSND`.
        let mut client_cfg = make_client_config("android", password, Some("LEGACY-RDP"), true);
        client_cfg.audio_playback_mode = Some(AudioPlaybackMode::Client);

        let audio_spy = Arc::new(Mutex::new(AudioSpyState::default()));
        let tcp = TcpStream::connect(listen_addr).await.unwrap();
        let client_addr = tcp.local_addr().unwrap();
        let mut framed = TokioFramed::new(tcp);
        let mut connector = ClientConnector::new(client_cfg, client_addr).with_static_channel(
            RdpsndClient::new(Box::new(SpyRdpsndClientHandler::new(audio_spy.clone()))),
        );

        let should_upgrade = ironrdp_tokio::connect_begin(&mut framed, &mut connector)
            .await
            .unwrap();
        let tcp_stream = framed.into_inner_no_leftover();
        let (tls_stream, server_cert) =
            ironrdp_tls::upgrade(tcp_stream, "localhost").await.unwrap();
        let server_pub_key = ironrdp_tls::extract_tls_server_public_key(&server_cert)
            .unwrap()
            .to_vec();
        let upgraded = ironrdp_tokio::mark_as_upgraded(should_upgrade, &mut connector);
        let mut tls_framed = TokioFramed::new(tls_stream);
        let outcome = ironrdp_tokio::connect_finalize(
            upgraded,
            connector,
            &mut tls_framed,
            &mut NoopNetworkClient,
            ServerName::new("localhost"),
            server_pub_key,
            None,
        )
        .await
        .unwrap();
        let mut conn_res = match outcome {
            ConnectionOutcome::Connected(res) => res,
            ConnectionOutcome::Redirected(_) => panic!("unexpected redirect"),
        };

        let mut saw_pointer = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            if audio_spy.lock().unwrap().waves_received >= 4 {
                break;
            }
            if let Ok(Ok((action, bytes))) =
                tokio::time::timeout(Duration::from_millis(250), tls_framed.read_pdu()).await
            {
                process_egfx_session_pdu(
                    &mut tls_framed,
                    &mut conn_res,
                    &mut saw_pointer,
                    action,
                    &bytes,
                )
                .await
                .unwrap();
            }
        }
        {
            let st = audio_spy.lock().unwrap();
            assert!(
                st.waves_received >= 4,
                "expected static RDPSND fallback waves when DRDYNVC is absent, got {st:?}"
            );
            assert_eq!(st.last_format, Some((48_000, 2, 16)));
            assert_eq!(st.last_wave_len, 3840);
        }

        drop(tls_framed);
        let _ = handle.quit("rdpsnd static fallback e2e complete");
        let _ = stop_tx.send(());
    };

    tokio::select! {
        res = server.run() => res.unwrap(),
        _ = async {
            client_flow.await;
            let _ = stop_rx.await;
        } => {}
    }
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[tokio::test]
#[ignore = "requires live Android rdpsd endpoint in RDPS_LIVE_ADDR"]
async fn live_target_rdpsnd_smoke() {
    let addr: SocketAddr = std::env::var("RDPS_LIVE_ADDR")
        .unwrap_or_else(|_| "127.0.0.1:3389".to_string())
        .parse()
        .expect("invalid RDPS_LIVE_ADDR");
    let user = std::env::var("RDPS_LIVE_USER").unwrap_or_else(|_| "android".to_string());
    let pass = std::env::var("RDPS_LIVE_PASS").expect("set RDPS_LIVE_PASS");

    let mut client_cfg = make_client_config(&user, &pass, Some("WIN11-AUDIO"), true);
    client_cfg.audio_playback_mode = Some(AudioPlaybackMode::Client);

    let audio_spy = Arc::new(Mutex::new(AudioSpyState::default()));
    let rdpsnd_dvc = RdpsndDvc::new(Box::new(SpyRdpsndClientHandler::new(audio_spy.clone())));
    let drdynvc = DrdynvcClient::new().with_dynamic_channel(rdpsnd_dvc);

    let tcp = TcpStream::connect(addr).await.unwrap();
    let client_addr = tcp.local_addr().unwrap();
    let mut framed = TokioFramed::new(tcp);
    let mut connector = ClientConnector::new(client_cfg, client_addr)
        .with_static_channel(drdynvc)
        .with_static_channel(RdpsndClient::new(Box::new(SpyRdpsndClientHandler::new(
            audio_spy.clone(),
        ))));

    let should_upgrade = ironrdp_tokio::connect_begin(&mut framed, &mut connector)
        .await
        .unwrap();
    let tcp_stream = framed.into_inner_no_leftover();
    let (tls_stream, server_cert) = ironrdp_tls::upgrade(tcp_stream, "localhost").await.unwrap();
    let server_pub_key = ironrdp_tls::extract_tls_server_public_key(&server_cert)
        .unwrap()
        .to_vec();
    let upgraded = ironrdp_tokio::mark_as_upgraded(should_upgrade, &mut connector);
    let mut tls_framed = TokioFramed::new(tls_stream);
    let outcome = ironrdp_tokio::connect_finalize(
        upgraded,
        connector,
        &mut tls_framed,
        &mut NoopNetworkClient,
        ServerName::new("localhost"),
        server_pub_key,
        None,
    )
    .await
    .unwrap();
    let mut conn_res = match outcome {
        ConnectionOutcome::Connected(res) => res,
        ConnectionOutcome::Redirected(_) => panic!("unexpected redirect"),
    };

    let mut saw_pointer = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        if audio_spy.lock().unwrap().waves_received >= 5 {
            break;
        }
        if let Ok(Ok((action, bytes))) =
            tokio::time::timeout(Duration::from_millis(250), tls_framed.read_pdu()).await
        {
            process_egfx_session_pdu(
                &mut tls_framed,
                &mut conn_res,
                &mut saw_pointer,
                action,
                &bytes,
            )
            .await
            .unwrap();
        }
    }

    let st = audio_spy.lock().unwrap();
    println!("LIVE RDPSND AUDIO SMOKE: {st:?}");
    assert!(
        st.waves_received >= 1,
        "expected live Android REMOTE_SUBMIX PCM waves over RDPSND, got {st:?}"
    );
}
