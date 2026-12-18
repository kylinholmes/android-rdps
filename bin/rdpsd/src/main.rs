mod control;

use std::io::Read;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Command as StdCommand;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::Parser;
use rdps_common::{
    CanvasMode, HelperUidPolicy, InputBackendPolicy, RdpsConfig, RootEnvProbe, SystemProbeReport,
    compute_nt_hash, config::DEFAULT_CONFIG_PATH,
};
use rdps_input::probe_uinput;
use rdps_server::{ServerTlsIdentity, build_rdp_server, parse_shortcuts_from_config};
use rdps_video::{SessionSourceConfig, run_helper_probe, wait_for_helpers_exit};

#[derive(Debug, Parser)]
#[command(
    name = "rdpsd",
    version,
    about = "High-performance standard RDP server for rooted Android devices"
)]
struct Cli {
    /// Path to TOML configuration file.
    #[arg(long, default_value = DEFAULT_CONFIG_PATH)]
    config: PathBuf,

    /// Path to `rdps-helper.dex` (auto-detected alongside binary if omitted).
    #[arg(long)]
    helper_dex: Option<PathBuf>,

    /// Detach and run `rdpsd` independently in the background (manages `rdpsd.pid` & `rdpsd.log`).
    #[arg(long)]
    daemon: bool,

    /// Boot entrypoint for `service.sh`: launches background `--daemon` only when `autostart = true`.
    #[arg(long)]
    boot_start: bool,

    /// Validate config/shortcuts and hot-reload the running background `rdpsd` daemon (`SIGHUP`).
    #[arg(long)]
    reload: bool,

    /// Gracefully stop the running background `rdpsd` daemon.
    #[arg(long)]
    stop: bool,

    /// Show daemon running state, autostart, shortcuts, and TLS fingerprints.
    #[arg(long)]
    status: bool,

    /// Validate configuration and print redacted summary.
    #[arg(long)]
    check_config: bool,

    /// Read plaintext password from stdin and output its NTLMv2 `nt_hash` hex.
    #[arg(long)]
    hash_password: bool,

    /// Read plaintext password from stdin and atomically update `username` + `nt_hash` in config.
    #[arg(long)]
    set_password: bool,

    /// Username to pair with `--set-password`.
    #[arg(long)]
    user: Option<String>,

    /// Atomically update `canvas_mode` (`client` or `device`) in config.
    #[arg(long)]
    set_canvas_mode: Option<String>,

    /// Enable or disable the Android in-stream cursor overlay (`true` or `false`).
    #[arg(long)]
    set_android_cursor: Option<bool>,

    /// Enable or disable the local RDP client cursor (`true` or `false`).
    #[arg(long)]
    set_client_cursor: Option<bool>,

    /// Atomically update listening port (`1..=65535`).
    #[arg(long)]
    set_port: Option<u16>,

    /// Atomically update target FPS (`1..=120`).
    #[arg(long)]
    set_fps: Option<u32>,

    /// Atomically update video bitrate in kbps (`200..=100000`).
    #[arg(long)]
    set_bitrate: Option<u32>,

    /// Enable or disable physical screen off while RDP session is active (`true` or `false`).
    #[arg(long)]
    set_turn_screen_off: Option<bool>,

    /// Enable or disable real-time system audio forwarding over RDPSND (`true` or `false`).
    #[arg(long)]
    set_audio: Option<bool>,

    /// Enable or disable boot autostart (`true` or `false`).
    #[arg(long)]
    set_autostart: Option<bool>,

    /// Set input injection backend (`auto`, `input_manager`, or `uinput`).
    #[arg(long)]
    set_input_backend: Option<String>,

    /// Set Back shortcut bindings (e.g. `Esc|Alt+Left|F1`).
    #[arg(long)]
    set_shortcut_back: Option<String>,

    /// Set Home shortcut bindings (e.g. `Win|Ctrl+Alt+H|F2`).
    #[arg(long)]
    set_shortcut_home: Option<String>,

    /// Set Recents shortcut bindings (e.g. `Menu|Ctrl+Alt+Tab|F3`).
    #[arg(long)]
    set_shortcut_recents: Option<String>,

    /// Set Rotation shortcut bindings (e.g. `Ctrl+Alt+Shift+R|F4`).
    #[arg(long)]
    set_rotation_shortcut: Option<String>,

    /// Export a ready-to-use `.rdp` connection profile (`keyboardhook:i:2`, `smart sizing:i:1`).
    #[arg(long)]
    export_rdp: Option<PathBuf>,

    /// Host IP or address written into `--export-rdp` (default `127.0.0.1`).
    #[arg(long, default_value = "127.0.0.1")]
    export_rdp_host: String,

    /// Print TLS certificate SHA-256 and SHA-1 fingerprints (generating cert if missing).
    #[arg(long)]
    fingerprint: bool,

    /// Export public TLS certificate (`cert.pem`) to the given path.
    #[arg(long)]
    export_cert: Option<PathBuf>,

    /// Run cross-ROM compatibility self-probe (capture, hardware H.264, input, rotation, power).
    #[arg(long)]
    probe: bool,

    /// Emit JSON output (used with `--status`, `--probe`, or `--fingerprint`).
    #[arg(long)]
    json: bool,

    /// Allow software H.264 encoder fallback during `--probe` (useful on x86_64 emulators).
    #[arg(long)]
    allow_sw: bool,

    /// Stream synthetic animated RGBA test frames instead of spawning `rdps-helper`.
    #[arg(long)]
    mock_source: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    if cli.hash_password {
        let pass = read_password_from_stdin()?;
        let hash = compute_nt_hash(&pass)?;
        println!("{hash}");
        return Ok(());
    }

    if cli.set_password {
        let user = cli
            .user
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .context("--set-password requires --user <username>")?;
        let pass = read_password_from_stdin()?;
        if pass.chars().count() < 8 {
            bail!("password must be at least 8 characters long");
        }
        let hash = compute_nt_hash(&pass)?;
        let mut cfg = RdpsConfig::load_or_default(&cli.config)?;
        cfg.username = user.to_string();
        cfg.nt_hash = hash;
        if let Some(mode_raw) = &cli.set_canvas_mode {
            cfg.canvas_mode = parse_canvas_mode_arg(mode_raw)?;
        }
        if let Some(ac) = cli.set_android_cursor {
            cfg.android_cursor = ac;
        }
        if let Some(cc) = cli.set_client_cursor {
            cfg.client_cursor = cc;
        }
        cfg.save_atomic_0600(&cli.config)?;
        println!(
            "Credentials updated for user '{}' in {}",
            user,
            cli.config.display()
        );
        return Ok(());
    }

    if cli.set_canvas_mode.is_some()
        || cli.set_android_cursor.is_some()
        || cli.set_client_cursor.is_some()
        || cli.set_port.is_some()
        || cli.set_fps.is_some()
        || cli.set_bitrate.is_some()
        || cli.set_turn_screen_off.is_some()
        || cli.set_audio.is_some()
        || cli.set_autostart.is_some()
        || cli.set_input_backend.is_some()
        || cli.set_shortcut_back.is_some()
        || cli.set_shortcut_home.is_some()
        || cli.set_shortcut_recents.is_some()
        || cli.set_rotation_shortcut.is_some()
    {
        let mut cfg = RdpsConfig::load_or_default(&cli.config)?;
        if let Some(mode_raw) = &cli.set_canvas_mode {
            cfg.canvas_mode = parse_canvas_mode_arg(mode_raw)?;
        }
        if let Some(ac) = cli.set_android_cursor {
            cfg.android_cursor = ac;
        }
        if let Some(cc) = cli.set_client_cursor {
            cfg.client_cursor = cc;
        }
        if let Some(port) = cli.set_port {
            cfg.port = port;
        }
        if let Some(fps) = cli.set_fps {
            cfg.fps = fps;
        }
        if let Some(br) = cli.set_bitrate {
            cfg.bitrate_kbps = br;
        }
        if let Some(off) = cli.set_turn_screen_off {
            cfg.turn_screen_off = off;
        }
        if let Some(audio) = cli.set_audio {
            cfg.audio_enabled = audio;
        }
        if let Some(auto) = cli.set_autostart {
            cfg.autostart = auto;
        }
        if let Some(ib) = &cli.set_input_backend {
            cfg.input_backend = parse_input_backend_arg(ib)?;
        }
        if let Some(s) = &cli.set_shortcut_back {
            cfg.shortcut_back = s.clone();
        }
        if let Some(s) = &cli.set_shortcut_home {
            cfg.shortcut_home = s.clone();
        }
        if let Some(s) = &cli.set_shortcut_recents {
            cfg.shortcut_recents = s.clone();
        }
        if let Some(s) = &cli.set_rotation_shortcut {
            cfg.rotation_shortcut = s.clone();
        }
        parse_shortcuts_from_config(&cfg)?;
        cfg.save_atomic_0600(&cli.config)?;
        println!("Updated configuration in {}", cli.config.display());
        return Ok(());
    }

    if let Some(dst) = &cli.export_rdp {
        let cfg = RdpsConfig::load_or_default(&cli.config)?;
        let content = format!(
            "full address:s:{host}:{port}\r\n\
             username:s:{user}\r\n\
             keyboardhook:i:2\r\n\
             smart sizing:i:1\r\n\
             desktopwidth:i:1280\r\n\
             desktopheight:i:720\r\n\
             audiomode:i:0\r\n\
             screen mode id:i:1\r\n",
            host = cli.export_rdp_host.trim(),
            port = cfg.port,
            user = cfg.username.trim(),
        );
        std::fs::write(dst, content)
            .with_context(|| format!("failed to export RDP profile to {}", dst.display()))?;
        println!("Exported RDP profile to {}", dst.display());
        return Ok(());
    }

    if cli.check_config {
        let cfg = RdpsConfig::load_or_default(&cli.config)?;
        parse_shortcuts_from_config(&cfg)?;
        println!("# Config path: {}", cli.config.display());
        println!(
            "# Credentials configured: {}",
            cfg.is_credentials_configured()
        );
        print!("{}", cfg.redacted_toml()?);
        return Ok(());
    }

    if cli.status {
        return print_daemon_status(&cli);
    }

    if cli.stop {
        return stop_background_daemon(&cli.config);
    }

    if cli.reload {
        return reload_background_daemon(&cli);
    }

    if cli.boot_start {
        let cfg = RdpsConfig::load_or_default(&cli.config)?;
        if !cfg.autostart {
            println!(
                "Autostart is disabled in {}; skipping boot startup",
                cli.config.display()
            );
            return Ok(());
        }
        return spawn_detached_daemon(&cli);
    }

    if cli.daemon {
        return spawn_detached_daemon(&cli);
    }

    if cli.fingerprint || cli.export_cert.is_some() {
        let cfg = RdpsConfig::load_or_default(&cli.config)?;
        let tls = ServerTlsIdentity::load_or_generate(&cfg.tls_cert, &cfg.tls_key)?;
        if let Some(dst) = &cli.export_cert {
            std::fs::copy(&cfg.tls_cert, dst).with_context(|| {
                format!(
                    "failed to export {} -> {}",
                    cfg.tls_cert.display(),
                    dst.display()
                )
            })?;
        }
        if cli.fingerprint {
            if cli.json {
                let val = serde_json::json!({
                    "cert_path": cfg.tls_cert,
                    "generated_fresh": tls.generated_fresh,
                    "sha256": tls.sha256_fingerprint,
                    "sha1": tls.sha1_fingerprint,
                });
                println!("{}", serde_json::to_string_pretty(&val)?);
            } else {
                println!("Certificate : {}", cfg.tls_cert.display());
                println!("SHA-256     : {}", tls.sha256_fingerprint);
                println!("SHA-1       : {}", tls.sha1_fingerprint);
            }
        }
        return Ok(());
    }

    if cli.probe {
        let cfg = RdpsConfig::load_or_default(&cli.config).unwrap_or_default();
        let report = execute_probe(&cli, &cfg).await;
        if cli.json {
            println!("{}", serde_json::to_string_pretty(&report)?);
        } else {
            print!("{}", report.format_human());
        }
        return Ok(());
    }

    run_foreground_supervisor(&cli).await
}

async fn run_foreground_supervisor(cli: &Cli) -> Result<()> {
    let initial_cfg = RdpsConfig::load_or_default(&cli.config)?;
    parse_shortcuts_from_config(&initial_cfg)?;
    init_tracing(&initial_cfg.log_level);

    let pid_file = RdpsConfig::pid_file_path(&cli.config);
    let _pid_guard = write_pid_file(&pid_file);

    control::spawn_local_control_server(cli.config.clone(), cli.helper_dex.clone());

    loop {
        let cfg = RdpsConfig::load_or_default(&cli.config)?;
        if let Err(err) = parse_shortcuts_from_config(&cfg) {
            tracing::error!(error = %err, "invalid shortcut binding in config");
            return Err(err);
        }

        if !cfg.is_credentials_configured() {
            tracing::warn!(
                config = %cli.config.display(),
                "No credentials configured (username / nt_hash missing); staying in unconfigured standby without binding TCP {}:{}",
                cfg.bind_addr,
                cfg.port
            );
            match wait_for_shutdown_or_reload().await? {
                SupervisorSignal::Shutdown => {
                    tracing::info!("Shutting down rdpsd cleanly from standby");
                    return Ok(());
                }
                SupervisorSignal::Reload => {
                    tracing::info!("SIGHUP received in standby; re-evaluating configuration");
                    continue;
                }
            }
        }

        let tls = ServerTlsIdentity::load_or_generate(&cfg.tls_cert, &cfg.tls_key)?;
        tracing::info!(
            cert = %cfg.tls_cert.display(),
            generated_fresh = tls.generated_fresh,
            sha256 = %tls.sha256_fingerprint,
            sha1 = %tls.sha1_fingerprint,
            "Loaded TLS 1.2+ RSA-2048 server identity"
        );

        let bind_addr: SocketAddr = format!("{}:{}", cfg.bind_addr, cfg.port)
            .parse()
            .with_context(|| format!("invalid bind address '{}:{}'", cfg.bind_addr, cfg.port))?;

        let source = if cli.mock_source {
            SessionSourceConfig::Mock {
                logical_width: 1080,
                logical_height: 2400,
                fps: if cfg.fps == 0 { 30 } else { cfg.fps },
            }
        } else {
            SessionSourceConfig::AndroidHelper {
                helper_dex: resolve_helper_dex(cli.helper_dex.as_deref()),
                uid_policy: cfg.helper_uid,
                fps: cfg.fps,
            }
        };

        let (mut server, reload_handle) = build_rdp_server(bind_addr, &cfg, tls, source)?;
        let server_handle = server.handle().clone();

        tracing::info!(
            %bind_addr,
            user = %cfg.username,
            autostart = cfg.autostart,
            canvas_mode = ?cfg.canvas_mode,
            policy = ?cfg.single_client_policy,
            shortcut_back = %cfg.shortcut_back,
            shortcut_home = %cfg.shortcut_home,
            shortcut_recents = %cfg.shortcut_recents,
            rotation_shortcut = %cfg.rotation_shortcut,
            mock_source = cli.mock_source,
            "rdpsd listening for standard RDP connections (Hybrid TLS + CredSSP/NTLMv2 enforced)"
        );

        let active_bind = (
            cfg.bind_addr.clone(),
            cfg.port,
            cfg.single_client_policy,
            cfg.canvas_mode,
            cfg.tls_cert.clone(),
            cfg.tls_key.clone(),
        );
        let config_path = cli.config.clone();

        let exit_reason = {
            let server_fut = server.run();
            tokio::pin!(server_fut);

            loop {
                tokio::select! {
                    res = &mut server_fut => {
                        if let Err(err) = res {
                            tracing::error!(error = %format!("{err:#}"), "RDP server exited with error");
                            return Err(anyhow::anyhow!("RDP server failed: {err}"));
                        }
                        break SupervisorSignal::Shutdown;
                    }
                    sig = wait_for_shutdown_or_reload() => {
                        match sig? {
                            SupervisorSignal::Shutdown => {
                                tracing::info!("Shutdown signal received; stopping RDP server");
                                let _ = server_handle.quit("daemon shutdown signal");
                                let _ = tokio::time::timeout(Duration::from_secs(2), &mut server_fut).await;
                                wait_for_helpers_exit(Duration::from_secs(2)).await;
                                break SupervisorSignal::Shutdown;
                            }
                            SupervisorSignal::Reload => {
                                match RdpsConfig::load_or_default(&config_path) {
                                    Ok(new_cfg) => {
                                        let next_bind = (
                                            new_cfg.bind_addr.clone(),
                                            new_cfg.port,
                                            new_cfg.single_client_policy,
                                            new_cfg.canvas_mode,
                                            new_cfg.tls_cert.clone(),
                                            new_cfg.tls_key.clone(),
                                        );
                                        if !new_cfg.is_credentials_configured() || next_bind != active_bind {
                                            tracing::info!(
                                                "Reload requires listener re-bind or standby transition; restarting listener loop"
                                            );
                                            let _ = server_handle.quit("listener reload");
                                            let _ = tokio::time::timeout(Duration::from_secs(2), &mut server_fut).await;
                                            wait_for_helpers_exit(Duration::from_secs(2)).await;
                                            break SupervisorSignal::Reload;
                                        }
                                        match reload_handle.reload_from_config(&new_cfg) {
                                            Ok(()) => {
                                                tracing::info!(
                                                    user = %new_cfg.username,
                                                    canvas_mode = ?new_cfg.canvas_mode,
                                                    shortcut_back = %new_cfg.shortcut_back,
                                                    shortcut_home = %new_cfg.shortcut_home,
                                                    shortcut_recents = %new_cfg.shortcut_recents,
                                                    rotation_shortcut = %new_cfg.rotation_shortcut,
                                                    "Hot-reloaded credentials and navigation shortcuts in-place without dropping active session"
                                                );
                                            }
                                            Err(err) => {
                                                tracing::warn!(error = %format!("{err:#}"), "Rejected SIGHUP reload; keeping previous valid config");
                                            }
                                        }
                                    }
                                    Err(err) => {
                                        tracing::warn!(error = %err, "Failed to parse config during SIGHUP reload; keeping previous config");
                                    }
                                }
                            }
                        }
                    }
                }
            }
        };

        if matches!(exit_reason, SupervisorSignal::Shutdown) {
            break;
        }
    }

    tracing::info!("Shutting down rdpsd cleanly");
    Ok(())
}

enum SupervisorSignal {
    Shutdown,
    #[cfg_attr(not(unix), allow(dead_code))]
    Reload,
}

async fn wait_for_shutdown_or_reload() -> Result<SupervisorSignal> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut sigterm =
            signal(SignalKind::terminate()).context("failed to install SIGTERM handler")?;
        let mut sighup =
            signal(SignalKind::hangup()).context("failed to install SIGHUP handler")?;
        tokio::select! {
            res = tokio::signal::ctrl_c() => {
                res.context("failed waiting for SIGINT")?;
                Ok(SupervisorSignal::Shutdown)
            }
            _ = sigterm.recv() => Ok(SupervisorSignal::Shutdown),
            _ = sighup.recv() => Ok(SupervisorSignal::Reload),
        }
    }
    #[cfg(not(unix))]
    {
        tokio::signal::ctrl_c()
            .await
            .context("failed waiting for Ctrl-C")?;
        Ok(SupervisorSignal::Shutdown)
    }
}

struct PidFileGuard {
    path: PathBuf,
}

impl Drop for PidFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn write_pid_file(pid_path: &Path) -> Option<PidFileGuard> {
    if let Some(parent) = pid_path.parent()
        && !parent.as_os_str().is_empty()
    {
        let _ = std::fs::create_dir_all(parent);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
    }
    let pid_str = format!("{}\n", std::process::id());
    if std::fs::write(pid_path, pid_str).is_ok() {
        Some(PidFileGuard {
            path: pid_path.to_path_buf(),
        })
    } else {
        None
    }
}

fn query_running_daemon_pid(config_path: &Path) -> Option<u32> {
    let pid_path = RdpsConfig::pid_file_path(config_path);
    let raw = std::fs::read_to_string(&pid_path).ok()?;
    let pid: u32 = raw.trim().parse().ok()?;
    if pid == 0 {
        return None;
    }

    #[cfg(unix)]
    {
        // Verify the PID is alive and belongs to `rdpsd` (prevents stale PID reuse false positives).
        let alive = unsafe { libc::kill(pid as libc::pid_t, 0) == 0 };
        if !alive {
            let _ = std::fs::remove_file(&pid_path);
            return None;
        }
        let comm_path = format!("/proc/{pid}/comm");
        if let Ok(comm) = std::fs::read_to_string(&comm_path)
            && !comm.trim().contains("rdpsd")
        {
            return None;
        }
        Some(pid)
    }

    #[cfg(not(unix))]
    {
        let _ = pid;
        None
    }
}

fn spawn_detached_daemon(cli: &Cli) -> Result<()> {
    let cfg = RdpsConfig::load_or_default(&cli.config)?;
    parse_shortcuts_from_config(&cfg)?;

    if let Some(existing_pid) = query_running_daemon_pid(&cli.config) {
        println!("rdpsd is already running in background (pid={existing_pid})");
        return Ok(());
    }

    let runtime_dir = RdpsConfig::runtime_dir(&cli.config);
    std::fs::create_dir_all(&runtime_dir)
        .with_context(|| format!("failed to create {}", runtime_dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&runtime_dir, std::fs::Permissions::from_mode(0o700));
    }

    let log_path = RdpsConfig::log_file_path(&cli.config);
    let log_out = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .with_context(|| format!("failed to open daemon log at {}", log_path.display()))?;
    let log_err = log_out
        .try_clone()
        .context("failed to duplicate daemon log file handle")?;

    let exe = std::env::current_exe().context("failed to locate current rdpsd executable")?;
    let mut cmd = StdCommand::new(exe);
    cmd.arg("--config")
        .arg(&cli.config)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::from(log_out))
        .stderr(std::process::Stdio::from(log_err));

    if let Some(dex) = &cli.helper_dex {
        cmd.arg("--helper-dex").arg(dex);
    }
    if cli.mock_source {
        cmd.arg("--mock-source");
    }

    #[cfg(unix)]
    unsafe {
        use std::os::unix::process::CommandExt;
        cmd.pre_exec(|| {
            // Detach into independent session so closing App/su shell never kills rdpsd.
            let _ = libc::setsid();
            Ok(())
        });
    }

    let child = cmd
        .spawn()
        .context("failed to spawn detached rdpsd daemon")?;
    let spawned_pid = child.id();

    // Wait briefly for PID file creation so `--status` immediately sees the running instance.
    for _ in 0..20 {
        if query_running_daemon_pid(&cli.config).is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }

    println!(
        "Started rdpsd in background (pid={spawned_pid}, log={})",
        log_path.display()
    );
    Ok(())
}

fn reload_background_daemon(cli: &Cli) -> Result<()> {
    let cfg = RdpsConfig::load_or_default(&cli.config)?;
    parse_shortcuts_from_config(&cfg)?;

    let Some(pid) = query_running_daemon_pid(&cli.config) else {
        println!("rdpsd is not currently running; starting background daemon with new config...");
        return spawn_detached_daemon(cli);
    };

    #[cfg(unix)]
    {
        let rc = unsafe { libc::kill(pid as libc::pid_t, libc::SIGHUP) };
        if rc != 0 {
            bail!(
                "failed to send SIGHUP to rdpsd (pid={pid}): {}",
                std::io::Error::last_os_error()
            );
        }
        println!("Reloaded rdpsd configuration via SIGHUP (pid={pid})");
        Ok(())
    }

    #[cfg(not(unix))]
    {
        bail!("SIGHUP reload requires a Unix/Android host (pid={pid})")
    }
}

fn stop_background_daemon(config_path: &Path) -> Result<()> {
    let Some(pid) = query_running_daemon_pid(config_path) else {
        println!("rdpsd is not running");
        return Ok(());
    };

    #[cfg(unix)]
    {
        let rc = unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
        if rc != 0 {
            bail!(
                "failed to send SIGTERM to rdpsd (pid={pid}): {}",
                std::io::Error::last_os_error()
            );
        }
        for _ in 0..30 {
            if query_running_daemon_pid(config_path).is_none() {
                println!("Stopped rdpsd (pid={pid})");
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
        let _ = std::fs::remove_file(RdpsConfig::pid_file_path(config_path));
        println!("Force-stopped unresponsive rdpsd (pid={pid})");
        Ok(())
    }

    #[cfg(not(unix))]
    {
        bail!("SIGTERM stop requires a Unix/Android host (pid={pid})")
    }
}

fn print_daemon_status(cli: &Cli) -> Result<()> {
    let cfg = RdpsConfig::load_or_default(&cli.config)?;
    let pid = query_running_daemon_pid(&cli.config);
    let running = pid.is_some();
    let creds_ok = cfg.is_credentials_configured();

    let (sha256_fp, sha1_fp) = if cfg.tls_cert.exists() && cfg.tls_key.exists() {
        match ServerTlsIdentity::load_or_generate(&cfg.tls_cert, &cfg.tls_key) {
            Ok(tls) => (Some(tls.sha256_fingerprint), Some(tls.sha1_fingerprint)),
            Err(_) => (None, None),
        }
    } else {
        (None, None)
    };

    if cli.json {
        let out = serde_json::json!({
            "running": running,
            "pid": pid,
            "autostart": cfg.autostart,
            "credentials_configured": creds_ok,
            "standby": running && !creds_ok,
            "bind_addr": cfg.bind_addr,
            "port": cfg.port,
            "username": cfg.username,
            "canvas_mode": cfg.canvas_mode,
            "fps": cfg.fps,
            "bitrate_kbps": cfg.bitrate_kbps,
            "turn_screen_off": cfg.turn_screen_off,
            "audio_enabled": cfg.audio_enabled,
            "input_backend": cfg.input_backend,
            "android_cursor": cfg.android_cursor,
            "client_cursor": cfg.client_cursor,
            "mouse_back_button": cfg.mouse_back_button,
            "shortcut_back": cfg.shortcut_back,
            "shortcut_home": cfg.shortcut_home,
            "shortcut_recents": cfg.shortcut_recents,
            "rotation_shortcut": cfg.rotation_shortcut,
            "sha256_fingerprint": sha256_fp,
            "sha1_fingerprint": sha1_fp,
        });
        println!("{}", serde_json::to_string_pretty(&out)?);
    } else {
        println!(
            "State       : {}",
            match (running, creds_ok) {
                (true, true) => format!("RUNNING (pid={})", pid.unwrap()),
                (true, false) => format!("STANDBY - awaiting password (pid={})", pid.unwrap()),
                (false, _) => "STOPPED".to_string(),
            }
        );
        println!("Autostart   : {}", cfg.autostart);
        println!("Listen      : {}:{}", cfg.bind_addr, cfg.port);
        println!("Username    : {} (configured={creds_ok})", cfg.username);
        println!("Canvas Mode : {:?}", cfg.canvas_mode);
        println!(
            "Cursors     : android_cursor={}, client_cursor={}",
            cfg.android_cursor, cfg.client_cursor
        );
        println!(
            "Shortcuts   : Back='{}', Home='{}', Recents='{}', Rotate='{}'",
            cfg.shortcut_back, cfg.shortcut_home, cfg.shortcut_recents, cfg.rotation_shortcut
        );
        if let (Some(s256), Some(s1)) = (sha256_fp, sha1_fp) {
            println!("SHA-256     : {s256}");
            println!("SHA-1       : {s1}");
        }
    }
    Ok(())
}

fn init_tracing(level: &str) {
    let filter = tracing_subscriber::EnvFilter::try_new(level)
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
}

pub(crate) fn build_status_json(config_path: &Path) -> Result<serde_json::Value> {
    let cfg = RdpsConfig::load_or_default(config_path)?;
    let pid = query_running_daemon_pid(config_path).or_else(|| Some(std::process::id()));
    let running = pid.is_some();
    let creds_ok = cfg.is_credentials_configured();

    let (sha256_fp, sha1_fp) = if cfg.tls_cert.exists() && cfg.tls_key.exists() {
        match ServerTlsIdentity::load_or_generate(&cfg.tls_cert, &cfg.tls_key) {
            Ok(tls) => (Some(tls.sha256_fingerprint), Some(tls.sha1_fingerprint)),
            Err(_) => (None, None),
        }
    } else {
        (None, None)
    };

    Ok(serde_json::json!({
        "running": running,
        "pid": pid,
        "autostart": cfg.autostart,
        "credentials_configured": creds_ok,
        "standby": running && !creds_ok,
        "bind_addr": cfg.bind_addr,
        "port": cfg.port,
        "username": cfg.username,
        "canvas_mode": cfg.canvas_mode,
        "fps": cfg.fps,
        "bitrate_kbps": cfg.bitrate_kbps,
        "turn_screen_off": cfg.turn_screen_off,
        "audio_enabled": cfg.audio_enabled,
        "input_backend": cfg.input_backend,
        "android_cursor": cfg.android_cursor,
        "client_cursor": cfg.client_cursor,
        "mouse_back_button": cfg.mouse_back_button,
        "shortcut_back": cfg.shortcut_back,
        "shortcut_home": cfg.shortcut_home,
        "shortcut_recents": cfg.shortcut_recents,
        "rotation_shortcut": cfg.rotation_shortcut,
        "sha256_fingerprint": sha256_fp,
        "sha1_fingerprint": sha1_fp,
    }))
}

pub(crate) async fn execute_probe_for_control(
    helper_dex: Option<&Path>,
    cfg: &RdpsConfig,
) -> SystemProbeReport {
    let dummy_cli = Cli {
        config: PathBuf::from(DEFAULT_CONFIG_PATH),
        helper_dex: helper_dex.map(Path::to_path_buf),
        daemon: false,
        boot_start: false,
        reload: false,
        stop: false,
        status: false,
        check_config: false,
        hash_password: false,
        set_password: false,
        user: None,
        set_canvas_mode: None,
        set_android_cursor: None,
        set_client_cursor: None,
        set_port: None,
        set_fps: None,
        set_bitrate: None,
        set_turn_screen_off: None,
        set_audio: None,
        set_autostart: None,
        set_input_backend: None,
        set_shortcut_back: None,
        set_shortcut_home: None,
        set_shortcut_recents: None,
        set_rotation_shortcut: None,
        export_rdp: None,
        export_rdp_host: "127.0.0.1".to_string(),
        fingerprint: false,
        export_cert: None,
        probe: true,
        json: false,
        allow_sw: true,
        mock_source: false,
    };
    execute_probe(&dummy_cli, cfg).await
}

pub(crate) fn parse_canvas_mode_arg(raw: &str) -> Result<CanvasMode> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "client" => Ok(CanvasMode::Client),
        "device" => Ok(CanvasMode::Device),
        other => bail!("invalid canvas mode '{other}': expected 'client' or 'device'"),
    }
}

pub(crate) fn parse_input_backend_arg(raw: &str) -> Result<InputBackendPolicy> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "auto" => Ok(InputBackendPolicy::Auto),
        "input_manager" | "inputmanager" => Ok(InputBackendPolicy::InputManager),
        "uinput" => Ok(InputBackendPolicy::Uinput),
        other => {
            bail!("invalid input_backend '{other}': expected 'auto', 'input_manager', or 'uinput'")
        }
    }
}

fn read_password_from_stdin() -> Result<String> {
    let mut raw = String::new();
    std::io::stdin()
        .read_to_string(&mut raw)
        .context("failed to read password from stdin")?;
    let trimmed = raw.trim_end_matches(['\r', '\n']).to_string();
    if trimmed.is_empty() {
        bail!("stdin password is empty (pipe password via stdin)");
    }
    Ok(trimmed)
}

fn resolve_helper_dex(explicit: Option<&Path>) -> PathBuf {
    if let Some(p) = explicit {
        return p.to_path_buf();
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join("rdps-helper.dex");
        if sibling.exists() {
            return sibling;
        }
    }
    let candidates = [
        "/data/adb/modules/rdpsd/bin/rdps-helper.dex",
        "/data/local/tmp/rdps-helper.dex",
        "build/android/rdps-helper.dex",
        "rdps-helper.dex",
    ];
    for c in candidates {
        let p = Path::new(c);
        if p.exists() {
            return p.to_path_buf();
        }
    }
    PathBuf::from("/data/adb/modules/rdpsd/bin/rdps-helper.dex")
}

async fn execute_probe(cli: &Cli, cfg: &RdpsConfig) -> SystemProbeReport {
    let root_env = collect_root_env();
    let uinput = probe_uinput();
    let dex_path = resolve_helper_dex(cli.helper_dex.as_deref());
    let is_emulator = root_env
        .device_model
        .as_deref()
        .map(|m| m.contains("sdk_") || m.contains("Emulator") || m.contains("Android SDK"))
        .unwrap_or(false);
    let allow_sw = cli.allow_sw || cfg.allow_software_encoder || is_emulator;

    let mut notes = Vec::new();
    if is_emulator && !cli.allow_sw && !cfg.allow_software_encoder {
        notes.push(
            "Emulator detected: enabled software AVC encoder fallback automatically for probe"
                .to_string(),
        );
    }

    let uid_policy: HelperUidPolicy = cfg.helper_uid;
    let (helper_spawn_mode, helper_error, helper) =
        match run_helper_probe(&dex_path, uid_policy, allow_sw).await {
            Ok((mode, report)) => (Some(mode), None, Some(report)),
            Err(err) => (None, Some(format!("{err:#}")), None),
        };

    let mut ready = false;
    if let Some(h) = &helper {
        let capture_ok = h.capture_display_manager.available || h.capture_surface_control.available;
        let encode_ok =
            h.live_encode.ok && h.live_encode.idr_received && h.live_encode.sps_pps_prepended;
        let input_ok = h.input_manager.available || uinput.can_create_virtual_device;

        if !capture_ok {
            notes.push(
                "Neither DisplayManager nor SurfaceControl mirror capture succeeded".to_string(),
            );
        }
        if !encode_ok {
            notes.push(format!(
                "Live H.264 Surface encode check failed: {}",
                h.live_encode.detail
            ));
        }
        if !h
            .encoders
            .iter()
            .any(|e| e.hardware && e.supports_surface_input)
        {
            notes.push(
                "No hardware Surface-input H.264 encoder detected (software encoder only)"
                    .to_string(),
            );
        }
        if h.input_manager.available {
            notes.push(
                "Primary input backend selected: InputManager (SOURCE_MOUSE + KeyEvent)"
                    .to_string(),
            );
        } else if uinput.can_create_virtual_device {
            notes.push(
                "InputManager blocked; automatic fallback to /dev/uinput is available".to_string(),
            );
        } else {
            notes.push("Both InputManager and /dev/uinput input backends failed".to_string());
        }

        ready = capture_ok && encode_ok && input_ok;
    } else {
        notes.push(format!(
            "Helper probe did not complete (expected dex at {})",
            dex_path.display()
        ));
    }

    SystemProbeReport {
        rdpsd_version: env!("CARGO_PKG_VERSION").to_string(),
        os_arch: format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
        root_env,
        uinput,
        helper_spawn_mode,
        helper_error,
        helper,
        ready_for_rdp: ready,
        notes,
    }
}

fn collect_root_env() -> RootEnvProbe {
    #[cfg(unix)]
    let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
    #[cfg(not(unix))]
    let (uid, gid) = (0u32, 0u32);

    let root_manager = if std::env::var_os("KSU").is_some() || Path::new("/data/adb/ksu").exists() {
        "KernelSU".to_string()
    } else if std::env::var_os("APATCH").is_some() || Path::new("/data/adb/ap").exists() {
        "APatch".to_string()
    } else if Path::new("/data/adb/magisk").exists() {
        "Magisk".to_string()
    } else if uid == 0 {
        "root/su (adb root or standalone)".to_string()
    } else {
        "non-root".to_string()
    };

    let selinux_mode = std::fs::read_to_string("/sys/fs/selinux/enforce")
        .ok()
        .map(|v| match v.trim() {
            "1" => "Enforcing".to_string(),
            "0" => "Permissive".to_string(),
            other => other.to_string(),
        })
        .unwrap_or_else(|| "Unavailable".to_string());

    let selinux_context = std::fs::read_to_string("/proc/self/attr/current")
        .ok()
        .map(|s| s.trim_matches(['\0', '\n', '\r', ' ']).to_string())
        .unwrap_or_else(|| "unknown".to_string());

    let android_release = getprop("ro.build.version.release");
    let sdk_int = getprop("ro.build.version.sdk").and_then(|s| s.parse::<u32>().ok());
    let device_model = getprop("ro.product.model");
    let rom_display_id = getprop("ro.build.display.id");

    RootEnvProbe {
        uid,
        gid,
        root_manager,
        selinux_mode,
        selinux_context,
        android_release,
        sdk_int,
        device_model,
        rom_display_id,
    }
}

fn getprop(key: &str) -> Option<String> {
    if !Path::new("/system/bin/getprop").exists() {
        return None;
    }
    let out = StdCommand::new("/system/bin/getprop")
        .arg(key)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let val = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if val.is_empty() { None } else { Some(val) }
}
