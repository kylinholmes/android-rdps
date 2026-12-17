use std::io::Read;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Command as StdCommand;

use anyhow::{Context, Result, bail};
use clap::Parser;
use rdps_common::{
    HelperUidPolicy, RdpsConfig, RootEnvProbe, SystemProbeReport, compute_nt_hash,
    config::DEFAULT_CONFIG_PATH,
};
use rdps_input::probe_uinput;
use rdps_server::{ServerTlsIdentity, build_rdp_server};
use rdps_video::{SessionSourceConfig, run_helper_probe};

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

    /// Print TLS certificate SHA-256 and SHA-1 fingerprints (generating cert if missing).
    #[arg(long)]
    fingerprint: bool,

    /// Export public TLS certificate (`cert.pem`) to the given path.
    #[arg(long)]
    export_cert: Option<PathBuf>,

    /// Run cross-ROM compatibility self-probe (capture, hardware H.264, input, rotation, power).
    #[arg(long)]
    probe: bool,

    /// Emit JSON output (used with `--probe` or `--fingerprint`).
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
        cfg.save_atomic_0600(&cli.config)?;
        println!(
            "Credentials updated for user '{}' in {}",
            user,
            cli.config.display()
        );
        return Ok(());
    }

    if cli.check_config {
        let cfg = RdpsConfig::load_or_default(&cli.config)?;
        println!("# Config path: {}", cli.config.display());
        println!(
            "# Credentials configured: {}",
            cfg.is_credentials_configured()
        );
        print!("{}", cfg.redacted_toml()?);
        return Ok(());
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

    let cfg = RdpsConfig::load_or_default(&cli.config)?;
    init_tracing(&cfg.log_level);

    if !cfg.is_credentials_configured() {
        tracing::warn!(
            config = %cli.config.display(),
            "No credentials configured (username / nt_hash missing); staying in unconfigured standby without binding TCP {}:{}",
            cfg.bind_addr,
            cfg.port
        );
        wait_for_shutdown_signal().await?;
        tracing::info!("Shutting down rdpsd cleanly from standby");
        return Ok(());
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
            fps: cfg.fps,
        }
    } else {
        SessionSourceConfig::AndroidHelper {
            helper_dex: resolve_helper_dex(cli.helper_dex.as_deref()),
            uid_policy: cfg.helper_uid,
            fps: cfg.fps,
        }
    };

    let mut server = build_rdp_server(bind_addr, &cfg, tls, source)?;
    let handle = server.handle().clone();

    tracing::info!(
        %bind_addr,
        user = %cfg.username,
        policy = ?cfg.single_client_policy,
        mock_source = cli.mock_source,
        "rdpsd listening for standard RDP connections (Hybrid TLS + CredSSP/NTLMv2 enforced)"
    );

    tokio::select! {
        res = server.run() => {
            if let Err(err) = res {
                tracing::error!(error = %format!("{err:#}"), "RDP server exited with error");
                return Err(anyhow::anyhow!("RDP server failed: {err}"));
            }
        }
        sig = wait_for_shutdown_signal() => {
            sig?;
            tracing::info!("Shutdown signal received; stopping RDP server");
            let _ = handle.quit("daemon shutdown signal");
        }
    }

    tracing::info!("Shutting down rdpsd cleanly");
    Ok(())
}

async fn wait_for_shutdown_signal() -> Result<()> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut sigterm =
            signal(SignalKind::terminate()).context("failed to install SIGTERM handler")?;
        tokio::select! {
            res = tokio::signal::ctrl_c() => {
                res.context("failed waiting for SIGINT")?;
            }
            _ = sigterm.recv() => {}
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        tokio::signal::ctrl_c()
            .await
            .context("failed waiting for Ctrl-C")
    }
}

fn init_tracing(level: &str) {
    let filter = tracing_subscriber::EnvFilter::try_new(level)
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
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
