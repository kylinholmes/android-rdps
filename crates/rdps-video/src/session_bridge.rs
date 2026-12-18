use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

static ACTIVE_HELPER_PROCESSES: AtomicUsize = AtomicUsize::new(0);

/// Waits up to `timeout` for all spawned `rdps-helper` session processes to complete graceful
/// teardown (cursor overlay removal, display power/rotation restore, MediaCodec release).
pub async fn wait_for_helpers_exit(timeout: Duration) {
    let deadline = tokio::time::Instant::now() + timeout;
    while ACTIVE_HELPER_PROCESSES.load(Ordering::Acquire) > 0 {
        if tokio::time::Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

#[cfg(unix)]
struct ActiveHelperGuard;

#[cfg(unix)]
impl ActiveHelperGuard {
    fn acquire() -> Self {
        ACTIVE_HELPER_PROCESSES.fetch_add(1, Ordering::AcqRel);
        Self
    }
}

#[cfg(unix)]
impl Drop for ActiveHelperGuard {
    fn drop(&mut self) {
        ACTIVE_HELPER_PROCESSES.fetch_sub(1, Ordering::AcqRel);
    }
}

#[cfg(unix)]
use anyhow::Context;
use anyhow::{Result, bail};
use bytes::Bytes;
use rdps_common::HelperUidPolicy;
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot, watch};

#[cfg(unix)]
use crate::helper::{configure_child_process, stage_helper_dex_for_runtime};
use crate::ipc::inspect_annex_b;
#[cfg(unix)]
use crate::ipc::{
    FLAG_KEYFRAME, FLAG_RAW_RGBA, FrameHeader, HEADER_LEN, IPC_MAGIC, IPC_VERSION, MsgType,
};

fn default_align() -> u32 {
    16
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplayInfoSnapshot {
    pub logical_width: u32,
    pub logical_height: u32,
    pub density_dpi: i32,
    pub rotation: i32,
    #[serde(default = "default_align")]
    pub align_w: u32,
    #[serde(default = "default_align")]
    pub align_h: u32,
    #[serde(default)]
    pub has_hw_avc: bool,
}

#[derive(Debug, Clone)]
pub struct AvcFramePacket {
    pub seq: u64,
    pub width: u32,
    pub height: u32,
    pub pts_us: u64,
    pub is_complete_idr: bool,
    pub data: Bytes,
}

#[derive(Debug, Clone)]
pub struct RgbaFramePacket {
    pub width: u32,
    pub height: u32,
    pub pts_us: u64,
    pub data: Bytes,
}

#[derive(Debug, Clone)]
pub struct AudioPcmPacket {
    pub pts_us: u64,
    pub data: Bytes,
}

#[derive(Debug, Clone)]
pub enum SessionEvent {
    DisplayChanged(DisplayInfoSnapshot),
    ClipboardChanged(String),
    AvcFrame(AvcFramePacket),
    RgbaFrame(RgbaFramePacket),
    AudioPcm(AudioPcmPacket),
}

#[derive(Debug, Clone)]
pub enum SessionSourceConfig {
    AndroidHelper {
        helper_dex: PathBuf,
        uid_policy: HelperUidPolicy,
        fps: u32,
    },
    Mock {
        logical_width: u32,
        logical_height: u32,
        fps: u32,
    },
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum ControlCommand {
    StartAvc {
        width: u32,
        height: u32,
        fps: u32,
        bitrate_kbps: u32,
        keyframe_interval_s: u32,
        allow_sw: bool,
    },
    RequestKeyframe,
    StartRgba {
        width: u32,
        height: u32,
        fps: u32,
    },
    SetCursor {
        visible: bool,
    },
    SetScreenOff {
        off: bool,
    },
    SetBitrate {
        bitrate_kbps: u32,
    },
    SetClipboard {
        text: String,
    },
    StartAudio {
        sample_rate: u32,
        channels: u16,
    },
    StopAudio,
    Stop,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum InputCommand {
    Mouse {
        op: &'static str,
        x: i32,
        y: i32,
        buttons: i32,
        btn: i32,
        vscroll: i32,
        hscroll: i32,
    },
    Key {
        keycode: i32,
        down: bool,
        meta: i32,
    },
    Unicode {
        code_unit: u16,
    },
    Rotate,
}

#[derive(Debug, Clone)]
pub struct InputCommandSender {
    tx: mpsc::Sender<InputCommand>,
}

impl InputCommandSender {
    pub fn send(&self, cmd: InputCommand) {
        if let Err(err) = self.tx.try_send(cmd) {
            tracing::debug!("dropping input command (helper channel full or closed): {err}");
        }
    }
}

/// Active session bridge connected to either an on-demand `rdps-helper` process over private
/// inherited anonymous pipes (`--session --stdio`, SELinux Enforcing safe across Android 11–16+)
/// or an in-process synthetic mock generator (for host integration tests).
///
/// Dropping `SessionBridge` immediately closes the pipes and kills the child `rdps-helper` process.
pub struct SessionBridge {
    pub initial_display: DisplayInfoSnapshot,
    pub spawn_mode: String,
    control_tx: mpsc::Sender<ControlCommand>,
    input_tx: InputCommandSender,
    display_rx: mpsc::Receiver<DisplayInfoSnapshot>,
    clipboard_rx: mpsc::Receiver<String>,
    avc_rx: mpsc::Receiver<AvcFramePacket>,
    audio_rx: mpsc::Receiver<AudioPcmPacket>,
    frame_rx: watch::Receiver<Option<RgbaFramePacket>>,
    _shutdown_tx: oneshot::Sender<()>,
}

impl SessionBridge {
    pub async fn start(source: &SessionSourceConfig) -> Result<Self> {
        match source {
            SessionSourceConfig::Mock {
                logical_width,
                logical_height,
                fps,
            } => Ok(Self::start_mock(*logical_width, *logical_height, *fps)),
            SessionSourceConfig::AndroidHelper {
                helper_dex,
                uid_policy,
                fps: _,
            } => Self::start_android_helper(helper_dex, *uid_policy).await,
        }
    }

    pub fn input_sender(&self) -> InputCommandSender {
        self.input_tx.clone()
    }

    pub async fn start_avc(
        &self,
        width: u32,
        height: u32,
        fps: u32,
        bitrate_kbps: u32,
        keyframe_interval_s: u32,
        allow_sw: bool,
    ) -> Result<()> {
        self.control_tx
            .send(ControlCommand::StartAvc {
                width,
                height,
                fps,
                bitrate_kbps,
                keyframe_interval_s,
                allow_sw,
            })
            .await
            .map_err(|_| anyhow::anyhow!("session bridge control channel closed"))
    }

    pub fn request_avc(
        &self,
        width: u32,
        height: u32,
        fps: u32,
        bitrate_kbps: u32,
        keyframe_interval_s: u32,
        allow_sw: bool,
    ) {
        let _ = self.control_tx.try_send(ControlCommand::StartAvc {
            width,
            height,
            fps,
            bitrate_kbps,
            keyframe_interval_s,
            allow_sw,
        });
    }

    pub fn request_keyframe(&self) {
        let _ = self.control_tx.try_send(ControlCommand::RequestKeyframe);
    }

    pub fn set_android_cursor(&self, visible: bool) {
        let _ = self
            .control_tx
            .try_send(ControlCommand::SetCursor { visible });
    }

    pub fn set_screen_off(&self, off: bool) {
        let _ = self
            .control_tx
            .try_send(ControlCommand::SetScreenOff { off });
    }

    pub fn set_bitrate(&self, bitrate_kbps: u32) {
        let _ = self
            .control_tx
            .try_send(ControlCommand::SetBitrate { bitrate_kbps });
    }

    pub fn set_clipboard(&self, text: String) {
        let _ = self
            .control_tx
            .try_send(ControlCommand::SetClipboard { text });
    }

    pub fn start_audio(&self, sample_rate: u32, channels: u16) {
        let _ = self.control_tx.try_send(ControlCommand::StartAudio {
            sample_rate,
            channels,
        });
    }

    pub fn stop_audio(&self) {
        let _ = self.control_tx.try_send(ControlCommand::StopAudio);
    }

    pub async fn start_rgba(&self, width: u32, height: u32, fps: u32) -> Result<()> {
        self.control_tx
            .send(ControlCommand::StartRgba { width, height, fps })
            .await
            .map_err(|_| anyhow::anyhow!("session bridge control channel closed"))
    }

    pub fn request_rgba(&self, width: u32, height: u32, fps: u32) {
        let _ = self
            .control_tx
            .try_send(ControlCommand::StartRgba { width, height, fps });
    }

    /// Cancel-safe wait for the next display change, clipboard change, H.264 Annex-B AU, or fallback RGBA frame.
    pub async fn next_event(&mut self) -> Option<SessionEvent> {
        tokio::select! {
            biased;
            maybe_disp = self.display_rx.recv() => {
                maybe_disp.map(SessionEvent::DisplayChanged)
            }
            maybe_clip = self.clipboard_rx.recv() => {
                maybe_clip.map(SessionEvent::ClipboardChanged)
            }
            maybe_audio = self.audio_rx.recv() => {
                maybe_audio.map(SessionEvent::AudioPcm)
            }
            maybe_avc = self.avc_rx.recv() => {
                maybe_avc.map(SessionEvent::AvcFrame)
            }
            res = self.frame_rx.changed() => {
                if res.is_err() {
                    return None;
                }
                let frame = self.frame_rx.borrow_and_update().clone();
                frame.map(SessionEvent::RgbaFrame)
            }
        }
    }

    fn start_mock(logical_width: u32, logical_height: u32, default_fps: u32) -> Self {
        let initial_display = DisplayInfoSnapshot {
            logical_width,
            logical_height,
            density_dpi: 420,
            rotation: 0,
            align_w: 16,
            align_h: 16,
            has_hw_avc: true,
        };
        let (control_tx, mut control_rx) = mpsc::channel::<ControlCommand>(16);
        let (input_raw_tx, mut input_rx) = mpsc::channel::<InputCommand>(256);
        let (display_tx, display_rx) = mpsc::channel::<DisplayInfoSnapshot>(8);
        let (clipboard_tx, clipboard_rx) = mpsc::channel::<String>(16);
        let (avc_tx, avc_rx) = mpsc::channel::<AvcFramePacket>(32);
        let (audio_tx, audio_rx) = mpsc::channel::<AudioPcmPacket>(24);
        let (frame_tx, frame_rx) = watch::channel::<Option<RgbaFramePacket>>(None);
        let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();

        tokio::spawn(async move {
            #[derive(Clone, Copy)]
            enum MockMode {
                Idle,
                Rgba(u32, u32),
                Avc(u32, u32),
            }

            let mut mode = MockMode::Idle;
            let mut audio_cfg: Option<(u32, u16)> = None;
            let mut audio_tick_idx: u64 = 0;
            let mut audio_interval = tokio::time::interval(Duration::from_millis(20));
            audio_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut force_idr = true;
            let mut avc_seq: u64 = 0;
            let mut cur_disp = initial_display;
            let mut tick_idx: u64 = 0;
            let mut interval = tokio::time::interval(Duration::from_millis(
                (1000 / default_fps.clamp(1, 60)) as u64,
            ));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => break,
                    maybe_ctrl = control_rx.recv() => {
                        match maybe_ctrl {
                            Some(ControlCommand::StartAvc { width, height, fps, .. }) => {
                                mode = MockMode::Avc(width, height);
                                force_idr = true;
                                avc_seq = 0;
                                interval = tokio::time::interval(Duration::from_millis((1000 / fps.clamp(1, 60)) as u64));
                                interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                            }
                            Some(ControlCommand::RequestKeyframe) => {
                                force_idr = true;
                            }
                            Some(ControlCommand::StartRgba { width, height, fps }) => {
                                mode = MockMode::Rgba(width, height);
                                interval = tokio::time::interval(Duration::from_millis((1000 / fps.clamp(1, 60)) as u64));
                                interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                            }
                            Some(ControlCommand::SetClipboard { text }) => {
                                if let Some(rest) = text.strip_prefix("__MOCK_ANDROID_COPY__:") {
                                    let _ = clipboard_tx.try_send(rest.to_string());
                                }
                            }
                            Some(ControlCommand::StartAudio { sample_rate, channels }) => {
                                audio_cfg = Some((sample_rate.max(8000), channels.clamp(1, 2)));
                                audio_tick_idx = 0;
                            }
                            Some(ControlCommand::StopAudio) => {
                                audio_cfg = None;
                            }
                            Some(ControlCommand::SetCursor { .. })
                            | Some(ControlCommand::SetScreenOff { .. })
                            | Some(ControlCommand::SetBitrate { .. }) => {}
                            Some(ControlCommand::Stop) => {
                                mode = MockMode::Idle;
                                audio_cfg = None;
                            }
                            None => break,
                        }
                    }
                    maybe_in = input_rx.recv() => {
                        if let Some(InputCommand::Rotate) = maybe_in {
                            cur_disp.rotation = (cur_disp.rotation + 1) & 3;
                            std::mem::swap(&mut cur_disp.logical_width, &mut cur_disp.logical_height);
                            let _ = display_tx.send(cur_disp).await;
                        }
                    }
                    _ = audio_interval.tick(), if audio_cfg.is_some() => {
                        if let Some((sr, ch)) = audio_cfg {
                            audio_tick_idx = audio_tick_idx.wrapping_add(1);
                            let pcm = generate_mock_pcm_20ms(sr, ch, audio_tick_idx);
                            let _ = audio_tx.try_send(AudioPcmPacket {
                                pts_us: audio_tick_idx * 20_000,
                                data: Bytes::from(pcm),
                            });
                        }
                    }
                    _ = interval.tick(), if !matches!(mode, MockMode::Idle) => {
                        tick_idx = tick_idx.wrapping_add(1);
                        match mode {
                            MockMode::Idle => {}
                            MockMode::Rgba(w, h) => {
                                let data = generate_mock_rgba_frame(w, h, tick_idx);
                                let _ = frame_tx.send(Some(RgbaFramePacket {
                                    width: w,
                                    height: h,
                                    pts_us: tick_idx * 33_333,
                                    data: Bytes::from(data),
                                }));
                            }
                            MockMode::Avc(w, h) => {
                                avc_seq = avc_seq.wrapping_add(1);
                                let emit_idr = force_idr || tick_idx.is_multiple_of(30);
                                force_idr = false;
                                let au = generate_mock_annex_b_au(emit_idr, tick_idx);
                                let is_complete_idr = inspect_annex_b(&au).is_complete_idr();
                                let _ = avc_tx.try_send(AvcFramePacket {
                                    seq: avc_seq,
                                    width: w,
                                    height: h,
                                    pts_us: tick_idx * 33_333,
                                    is_complete_idr,
                                    data: Bytes::from(au),
                                });
                            }
                        }
                    }
                }
            }
        });

        Self {
            initial_display,
            spawn_mode: "mock".to_string(),
            control_tx,
            input_tx: InputCommandSender { tx: input_raw_tx },
            display_rx,
            clipboard_rx,
            avc_rx,
            audio_rx,
            frame_rx,
            _shutdown_tx: shutdown_tx,
        }
    }

    #[cfg(not(unix))]
    async fn start_android_helper(
        _helper_dex: &Path,
        _uid_policy: HelperUidPolicy,
    ) -> Result<Self> {
        bail!(
            "Android helper session IPC requires a Unix/Android target (use --mock-source on Windows host)"
        );
    }

    #[cfg(unix)]
    async fn start_android_helper(helper_dex: &Path, uid_policy: HelperUidPolicy) -> Result<Self> {
        if !helper_dex.exists() {
            bail!("helper dex not found at {}", helper_dex.display());
        }
        let staged_dex = stage_helper_dex_for_runtime(helper_dex)?;

        let running_as_root = unsafe { libc::geteuid() == 0 };
        let attempts: Vec<(&str, bool)> = if !running_as_root {
            vec![("shell(no-root)", false)]
        } else {
            match uid_policy {
                HelperUidPolicy::Auto => vec![("root(uid=0)", false), ("shell(uid=2000)", true)],
                HelperUidPolicy::Shell => vec![("shell(uid=2000)", true)],
                HelperUidPolicy::Root => vec![("root(uid=0)", false)],
            }
        };

        let mut errors = Vec::new();
        for (label, drop_to_shell) in attempts {
            match spawn_android_session_once(&staged_dex, label, drop_to_shell).await {
                Ok(bridge) => return Ok(bridge),
                Err(err) => {
                    tracing::warn!(mode = label, error = %format!("{err:#}"), "helper session spawn attempt failed");
                    errors.push(format!("{label}: {err:#}"));
                }
            }
        }
        bail!(
            "all helper session spawn attempts failed: {}",
            errors.join(" | ")
        )
    }
}

fn generate_mock_annex_b_au(is_idr: bool, tick: u64) -> Vec<u8> {
    if is_idr {
        // Minimal Annex-B Baseline SPS (NAL 7) + PPS (NAL 8) + IDR slice (NAL 5)
        vec![
            0x00,
            0x00,
            0x00,
            0x01,
            0x67,
            0x42,
            0xC0,
            0x1F,
            0xDA,
            0x01,
            0x40,
            0x16,
            0xEC,
            0x04,
            0x40,
            0x00,
            0x00,
            0x03,
            0x00,
            0x40,
            0x00,
            0x00,
            0x0F,
            0x03,
            0xC5,
            0x8B,
            0xB8,
            0x00,
            0x00,
            0x00,
            0x01,
            0x68,
            0xCE,
            0x3C,
            0x80,
            0x00,
            0x00,
            0x00,
            0x01,
            0x65,
            0x88,
            0x84,
            0x00,
            0x10,
            (tick & 0xFF) as u8,
        ]
    } else {
        // Non-IDR P-slice (NAL 1)
        vec![
            0x00,
            0x00,
            0x00,
            0x01,
            0x41,
            0x9A,
            0x24,
            0x6C,
            (tick & 0xFF) as u8,
        ]
    }
}

fn generate_mock_rgba_frame(width: u32, height: u32, tick: u64) -> Vec<u8> {
    let w = width as usize;
    let h = height as usize;
    let mut buf = vec![0u8; w * h * 4];
    let bar_x = ((tick as usize) * 8) % w.max(1);
    for y in 0..h {
        let row_off = y * w * 4;
        let g = ((y * 255) / h.max(1)) as u8;
        for x in 0..w {
            let px = row_off + x * 4;
            let highlight = x >= bar_x && x < (bar_x + 24).min(w);
            buf[px] = if highlight {
                0xFF
            } else {
                ((x * 255) / w.max(1)) as u8
            };
            buf[px + 1] = if highlight { 0xE0 } else { g };
            buf[px + 2] = if highlight { 0x40 } else { 0x90 };
            buf[px + 3] = 0xFF;
        }
    }
    buf
}

/// Generates a 20ms signed 16-bit little-endian 440 Hz sine wave PCM chunk for mock/E2E testing.
fn generate_mock_pcm_20ms(sample_rate: u32, channels: u16, tick: u64) -> Vec<u8> {
    let ch = channels.clamp(1, 2) as usize;
    let frames = (sample_rate / 50).max(1) as usize;
    let mut out = Vec::with_capacity(frames * ch * 2);
    let base_frame = tick.saturating_sub(1) * (frames as u64);
    let omega = 2.0 * std::f64::consts::PI * 440.0 / (sample_rate.max(8000) as f64);
    for i in 0..frames {
        let sample = (((base_frame + i as u64) as f64 * omega).sin() * 8192.0) as i16;
        let bytes = sample.to_le_bytes();
        for _ in 0..ch {
            out.extend_from_slice(&bytes);
        }
    }
    out
}

#[cfg(unix)]
#[derive(Debug, Deserialize)]
struct HelperEventEnvelope {
    event: String,
    #[serde(default)]
    logical_width: u32,
    #[serde(default)]
    logical_height: u32,
    #[serde(default)]
    density_dpi: i32,
    #[serde(default)]
    rotation: i32,
    #[serde(default = "default_align")]
    align_w: u32,
    #[serde(default = "default_align")]
    align_h: u32,
    #[serde(default)]
    has_hw_avc: bool,
    #[serde(default)]
    encoder: String,
    #[serde(default)]
    hardware: bool,
    #[serde(default)]
    tier: String,
    #[serde(default)]
    capture_backend: String,
    #[serde(default)]
    width: u32,
    #[serde(default)]
    height: u32,
    #[serde(default)]
    text: String,
}

#[cfg(unix)]
async fn read_aligned_initial_header<R: tokio::io::AsyncRead + Unpin>(
    reader: &mut R,
) -> Result<FrameHeader> {
    use tokio::io::AsyncReadExt;

    let mut magic_prefix = [0u8; 6];
    magic_prefix[0..4].copy_from_slice(&IPC_MAGIC.to_le_bytes());
    magic_prefix[4..6].copy_from_slice(&IPC_VERSION.to_le_bytes());

    let mut matched = 0usize;
    let mut scanned = 0usize;
    while matched < magic_prefix.len() {
        if scanned > 4096 {
            bail!("exceeded 4 KiB without encountering RDPS IPC magic header");
        }
        let mut b = [0u8; 1];
        reader
            .read_exact(&mut b)
            .await
            .context("EOF before initial RDPS IPC magic header")?;
        scanned += 1;
        if b[0] == magic_prefix[matched] {
            matched += 1;
        } else if b[0] == magic_prefix[0] {
            matched = 1;
        } else {
            matched = 0;
        }
    }

    let mut hdr_buf = [0u8; HEADER_LEN];
    hdr_buf[0..6].copy_from_slice(&magic_prefix);
    reader
        .read_exact(&mut hdr_buf[6..])
        .await
        .context("EOF reading initial RDPS IPC header body")?;
    FrameHeader::decode(&hdr_buf).context("invalid initial IPC header")
}

#[cfg(unix)]
async fn spawn_android_session_once(
    dex_path: &Path,
    label: &str,
    drop_to_shell: bool,
) -> Result<SessionBridge> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::process::Command;

    let app_process = if Path::new("/system/bin/app_process64").exists() {
        "/system/bin/app_process64"
    } else {
        "/system/bin/app_process"
    };
    if !Path::new(app_process).exists() {
        bail!("{app_process} not found");
    }

    let mut cmd = if drop_to_shell && Path::new("/system/bin/sh").exists() {
        let mut c = Command::new("/system/bin/sh");
        c.arg("-c").arg("exec \"$@\"").arg("sh").arg(app_process);
        c
    } else {
        Command::new(app_process)
    };

    if Path::new("/data/local/tmp").exists() {
        cmd.current_dir("/data/local/tmp");
    }
    cmd.env("CLASSPATH", dex_path)
        .arg("/system/bin")
        .arg("--nice-name=rdps-helper")
        .arg("com.androidrdps.helper.Main")
        .arg("--session")
        .arg("--stdio")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        // Do NOT set `kill_on_drop(true)`: runtime teardown would send an uncatchable `SIGKILL`
        // before `rdps-helper` can remove its SurfaceFlinger cursor overlay. Instead we explicitly
        // close stdin (EOF) -> SIGTERM -> SIGKILL below, and `PR_SET_PDEATHSIG = SIGTERM` handles
        // unexpected parent death gracefully via ART's shutdown hook.
        .kill_on_drop(false);

    unsafe {
        cmd.pre_exec(move || configure_child_process(drop_to_shell));
    }

    let mut child = cmd
        .spawn()
        .context("failed to spawn rdps-helper --session --stdio")?;
    let active_guard = ActiveHelperGuard::acquire();
    let mut writer = child.stdin.take().context("missing child stdin pipe")?;
    let mut reader = child.stdout.take().context("missing child stdout pipe")?;
    if let Some(stderr) = child.stderr.take() {
        tokio::spawn(async move {
            use tokio::io::{AsyncBufReadExt, BufReader};
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if !line.trim().is_empty() {
                    tracing::warn!(target: "rdps_helper", "{}", line.trim());
                }
            }
        });
    }

    let init_res = tokio::time::timeout(Duration::from_secs(4), async {
        let hdr = read_aligned_initial_header(&mut reader).await?;
        if hdr.msg_type != MsgType::EventJson {
            bail!("expected initial EventJson, got {:?}", hdr.msg_type);
        }
        let mut payload = vec![0u8; hdr.payload_len as usize];
        reader
            .read_exact(&mut payload)
            .await
            .context("EOF reading initial display_info payload")?;
        let env: HelperEventEnvelope =
            serde_json::from_slice(&payload).context("invalid display_info JSON")?;
        if env.event != "display_info" || env.logical_width == 0 || env.logical_height == 0 {
            bail!(
                "unexpected initial event payload: {}",
                String::from_utf8_lossy(&payload)
            );
        }
        Ok(DisplayInfoSnapshot {
            logical_width: env.logical_width,
            logical_height: env.logical_height,
            density_dpi: env.density_dpi,
            rotation: env.rotation,
            align_w: env.align_w.max(16),
            align_h: env.align_h.max(16),
            has_hw_avc: env.has_hw_avc,
        })
    })
    .await;

    let initial_display = match init_res {
        Ok(Ok(disp)) => disp,
        Ok(Err(err)) => {
            drop(writer);
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err(err);
        }
        Err(_) => {
            drop(writer);
            let _ = child.kill().await;
            let _ = child.wait().await;
            bail!("timed out waiting for initial display_info from rdps-helper");
        }
    };

    let (control_tx, mut control_rx) = mpsc::channel::<ControlCommand>(16);
    let (input_raw_tx, mut input_rx) = mpsc::channel::<InputCommand>(256);
    let (display_tx, display_rx) = mpsc::channel::<DisplayInfoSnapshot>(8);
    let (clipboard_tx, clipboard_rx) = mpsc::channel::<String>(16);
    let (avc_tx, avc_rx) = mpsc::channel::<AvcFramePacket>(32);
    let (audio_tx, audio_rx) = mpsc::channel::<AudioPcmPacket>(24);
    let (frame_tx, frame_rx) = watch::channel::<Option<RgbaFramePacket>>(None);
    let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();

    // `(width, height, generation_seq_reset)` shared between control writer and frame reader.
    let active_dims = std::sync::Arc::new(std::sync::Mutex::new((0u32, 0u32)));
    let active_dims_writer = active_dims.clone();
    let active_dims_reader = active_dims;

    let writer_handle = tokio::spawn(async move {
        loop {
            tokio::select! {
                biased;
                maybe_ctrl = control_rx.recv() => {
                    let Some(ctrl) = maybe_ctrl else { break };
                    match &ctrl {
                        ControlCommand::StartAvc { width, height, .. }
                        | ControlCommand::StartRgba { width, height, .. } => {
                            *active_dims_writer.lock().unwrap() = (*width, *height);
                        }
                        ControlCommand::RequestKeyframe
                        | ControlCommand::SetCursor { .. }
                        | ControlCommand::SetScreenOff { .. }
                        | ControlCommand::SetBitrate { .. }
                        | ControlCommand::SetClipboard { .. }
                        | ControlCommand::StartAudio { .. }
                        | ControlCommand::StopAudio
                        | ControlCommand::Stop => {}
                    }
                    let Ok(payload) = serde_json::to_vec(&ctrl) else { continue };
                    let hdr = FrameHeader {
                        msg_type: MsgType::ControlJson,
                        pts_us: 0,
                        flags: 0,
                        payload_len: payload.len() as u32,
                    };
                    if writer.write_all(&hdr.encode()).await.is_err()
                        || writer.write_all(&payload).await.is_err()
                        || writer.flush().await.is_err()
                    {
                        break;
                    }
                }
                maybe_in = input_rx.recv() => {
                    let Some(cmd) = maybe_in else { break };
                    let Ok(payload) = serde_json::to_vec(&cmd) else { continue };
                    let hdr = FrameHeader {
                        msg_type: MsgType::InputCmd,
                        pts_us: 0,
                        flags: 0,
                        payload_len: payload.len() as u32,
                    };
                    if writer.write_all(&hdr.encode()).await.is_err()
                        || writer.write_all(&payload).await.is_err()
                        || writer.flush().await.is_err()
                    {
                        break;
                    }
                }
            }
        }
    });

    let reader_handle = tokio::spawn(async move {
        let mut hdr_buf = [0u8; HEADER_LEN];
        let mut avc_seq: u64 = 0;
        let mut current_avc_dims = (0u32, 0u32);

        while reader.read_exact(&mut hdr_buf).await.is_ok() {
            let Ok(hdr) = FrameHeader::decode(&hdr_buf) else {
                tracing::warn!("invalid IPC frame header from rdps-helper; closing stream");
                break;
            };
            let mut payload = vec![0u8; hdr.payload_len as usize];
            if reader.read_exact(&mut payload).await.is_err() {
                break;
            }
            match hdr.msg_type {
                MsgType::EventJson => {
                    if let Ok(env) = serde_json::from_slice::<HelperEventEnvelope>(&payload) {
                        if env.event == "display_info"
                            && env.logical_width > 0
                            && env.logical_height > 0
                        {
                            let _ = display_tx
                                .send(DisplayInfoSnapshot {
                                    logical_width: env.logical_width,
                                    logical_height: env.logical_height,
                                    density_dpi: env.density_dpi,
                                    rotation: env.rotation,
                                    align_w: env.align_w.max(16),
                                    align_h: env.align_h.max(16),
                                    has_hw_avc: env.has_hw_avc,
                                })
                                .await;
                        } else if env.event == "clipboard_changed" && !env.text.is_empty() {
                            if clipboard_tx.try_send(env.text).is_err() {
                                tracing::debug!(
                                    "dropping clipboard_changed event (queue full or closed)"
                                );
                            }
                        } else if env.event == "encoder_ready" {
                            current_avc_dims = (env.width, env.height);
                            avc_seq = 0;
                            tracing::info!(
                                encoder = %env.encoder,
                                hardware = env.hardware,
                                tier = %env.tier,
                                capture_backend = %env.capture_backend,
                                width = env.width,
                                height = env.height,
                                "GPU -> DMA-BUF Surface -> MediaCodec H.264 pipeline active (zero CPU pixel readback)"
                            );
                        }
                    }
                }
                MsgType::VideoAu if (hdr.flags & FLAG_RAW_RGBA) != 0 => {
                    let (w, h) = *active_dims_reader.lock().unwrap();
                    let expected = (w as usize).saturating_mul(h as usize).saturating_mul(4);
                    if w > 0 && h > 0 && payload.len() == expected {
                        let _ = frame_tx.send(Some(RgbaFramePacket {
                            width: w,
                            height: h,
                            pts_us: hdr.pts_us,
                            data: Bytes::from(payload),
                        }));
                    }
                }
                MsgType::VideoAu => {
                    let (w, h) = if current_avc_dims.0 > 0 && current_avc_dims.1 > 0 {
                        current_avc_dims
                    } else {
                        *active_dims_reader.lock().unwrap()
                    };
                    if w > 0 && h > 0 && !payload.is_empty() {
                        avc_seq = avc_seq.wrapping_add(1);
                        let annex_b = inspect_annex_b(&payload);
                        let is_complete_idr = ((hdr.flags & FLAG_KEYFRAME) != 0 || annex_b.has_idr)
                            && annex_b.is_complete_idr();
                        if let Err(err) = avc_tx.try_send(AvcFramePacket {
                            seq: avc_seq,
                            width: w,
                            height: h,
                            pts_us: hdr.pts_us,
                            is_complete_idr,
                            data: Bytes::from(payload),
                        }) {
                            tracing::debug!(
                                seq = avc_seq,
                                "AVC IPC queue full; dropped AU (GopBackpressureGate will recover on next IDR): {err}"
                            );
                        }
                    }
                }
                MsgType::AudioPcm => {
                    if !payload.is_empty() {
                        let _ = audio_tx.try_send(AudioPcmPacket {
                            pts_us: hdr.pts_us,
                            data: Bytes::from(payload),
                        });
                    }
                }
                _ => {}
            }
        }
    });

    tokio::spawn(async move {
        let _active_guard = active_guard;
        let mut child_exited = false;
        tokio::select! {
            _ = &mut shutdown_rx => {}
            _ = child.wait() => {
                child_exited = true;
            }
        }
        // Abort pipe tasks and await their handles so child stdin closes (`EOF`), allowing
        // `rdps-helper`'s `finally` block to remove its SurfaceFlinger cursor overlay, restore
        // display power/rotation, and release MediaCodec cleanly before any signal is needed.
        writer_handle.abort();
        reader_handle.abort();
        let _ = writer_handle.await;
        let _ = reader_handle.await;
        if !child_exited
            && tokio::time::timeout(Duration::from_millis(800), child.wait())
                .await
                .is_err()
        {
            if let Some(pid) = child.id() {
                // Escalate to SIGTERM first so ART's JVM shutdown hook cleans up SurfaceFlinger
                // even if the main thread is blocked in rotation/MediaCodec.
                unsafe {
                    let _ = libc::kill(pid as libc::pid_t, libc::SIGTERM);
                }
            }
            if tokio::time::timeout(Duration::from_millis(800), child.wait())
                .await
                .is_err()
            {
                let _ = child.kill().await;
                let _ = child.wait().await;
            }
        }
    });

    Ok(SessionBridge {
        initial_display,
        spawn_mode: label.to_string(),
        control_tx,
        input_tx: InputCommandSender { tx: input_raw_tx },
        display_rx,
        clipboard_rx,
        avc_rx,
        audio_rx,
        frame_rx,
        _shutdown_tx: shutdown_tx,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn mock_session_bridge_streams_avc_annex_b_and_rotates() {
        let mut bridge = SessionBridge::start(&SessionSourceConfig::Mock {
            logical_width: 1080,
            logical_height: 2400,
            fps: 30,
        })
        .await
        .unwrap();

        bridge.start_avc(320, 720, 30, 8000, 2, true).await.unwrap();
        let ev1 = tokio::time::timeout(Duration::from_secs(2), bridge.next_event())
            .await
            .unwrap()
            .unwrap();
        match ev1 {
            SessionEvent::AvcFrame(pkt) => {
                assert_eq!(pkt.seq, 1);
                assert!(
                    pkt.is_complete_idr,
                    "first frame must be complete SPS+PPS+IDR"
                );
            }
            other => panic!("expected AvcFrame, got {other:?}"),
        }

        let ev2 = tokio::time::timeout(Duration::from_secs(2), bridge.next_event())
            .await
            .unwrap()
            .unwrap();
        match ev2 {
            SessionEvent::AvcFrame(pkt) => {
                assert_eq!(pkt.seq, 2);
                assert!(!pkt.is_complete_idr, "second frame should be delta P-frame");
            }
            other => panic!("expected AvcFrame, got {other:?}"),
        }

        bridge.input_sender().send(InputCommand::Rotate);
        let mut saw_rotate = false;
        for _ in 0..5 {
            if let Some(SessionEvent::DisplayChanged(disp)) =
                tokio::time::timeout(Duration::from_secs(2), bridge.next_event())
                    .await
                    .unwrap()
            {
                assert_eq!(disp.logical_width, 2400);
                assert_eq!(disp.logical_height, 1080);
                saw_rotate = true;
                break;
            }
        }
        assert!(saw_rotate);
    }
}
