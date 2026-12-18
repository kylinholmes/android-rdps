//! Loopback-only (`127.0.0.1:3390`) typed control RPC for `com.androidrdps.manager`.
//!
//! Security model:
//! - Binds strictly to `127.0.0.1:3390` (never exposed to LAN/Wi-Fi).
//! - On Linux/Android, verifies every connecting peer's kernel UID via `/proc/net/tcp`
//!   (and `/proc/net/tcp6`) against `0` (root), `2000` (shell), or the exact installed UID
//!   of `com.androidrdps.manager` (from `/data/system/packages.list` or `pm list packages -U`).
//! - Exposes ONLY a fixed set of strictly typed configuration/status/probe RPCs; zero
//!   arbitrary shell command execution.

#[cfg(any(target_os = "linux", target_os = "android"))]
use std::net::IpAddr;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
#[cfg(any(target_os = "linux", target_os = "android"))]
use std::process::Command as StdCommand;
use std::time::Duration;

use rdps_common::{RdpsConfig, compute_nt_hash};
use rdps_server::{ServerTlsIdentity, parse_shortcuts_from_config};
use serde::Deserialize;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

use crate::{
    build_status_json, execute_probe_for_control, parse_canvas_mode_arg, parse_input_backend_arg,
};

pub const LOCAL_CONTROL_PORT: u16 = 3390;
const MANAGER_PACKAGE: &str = "com.androidrdps.manager";
const MAX_REQUEST_BYTES: usize = 16 * 1024;

#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum ControlRequest {
    Status,
    Reload,
    Stop,
    Probe,
    SetPassword {
        username: String,
        password: String,
    },
    SetConfig {
        canvas_mode: Option<String>,
        android_cursor: Option<bool>,
        client_cursor: Option<bool>,
        turn_screen_off: Option<bool>,
        audio_enabled: Option<bool>,
        autostart: Option<bool>,
        port: Option<u16>,
        fps: Option<u32>,
        bitrate_kbps: Option<u32>,
        input_backend: Option<String>,
        shortcut_back: Option<String>,
        shortcut_home: Option<String>,
        shortcut_recents: Option<String>,
        rotation_shortcut: Option<String>,
    },
    ExportProfiles {
        host: Option<String>,
    },
}

pub fn spawn_local_control_server(config_path: PathBuf, helper_dex: Option<PathBuf>) {
    tokio::spawn(async move {
        let addr: SocketAddr = ([127, 0, 0, 1], LOCAL_CONTROL_PORT).into();
        let listener = match TcpListener::bind(addr).await {
            Ok(l) => {
                tracing::info!(%addr, "Local manager control RPC listening (kernel UID verified)");
                l
            }
            Err(err) => {
                tracing::warn!(%addr, %err, "Failed to bind local manager control RPC");
                return;
            }
        };

        loop {
            let Ok((stream, peer)) = listener.accept().await else {
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            };
            let cfg_path = config_path.clone();
            let dex = helper_dex.clone();
            tokio::spawn(async move {
                handle_client(stream, peer, cfg_path, dex).await;
            });
        }
    });
}

async fn handle_client(
    mut stream: TcpStream,
    peer: SocketAddr,
    config_path: PathBuf,
    helper_dex: Option<PathBuf>,
) {
    if !peer.ip().is_loopback() {
        return;
    }

    if let Err(reason) = verify_peer_uid(peer) {
        tracing::warn!(%peer, %reason, "Rejected unauthorized local control RPC peer");
        let resp = serde_json::json!({ "ok": false, "error": reason });
        let _ = write_json_line(&mut stream, &resp).await;
        return;
    }

    let (reader, mut writer) = stream.into_split();
    let mut buf_reader = BufReader::new(reader);
    let mut line = String::new();
    let read_res =
        tokio::time::timeout(Duration::from_secs(5), buf_reader.read_line(&mut line)).await;
    let Ok(Ok(n)) = read_res else {
        return;
    };
    if n == 0 || line.len() > MAX_REQUEST_BYTES {
        let resp = serde_json::json!({ "ok": false, "error": "invalid or oversized request" });
        let _ = write_json_line_split(&mut writer, &resp).await;
        return;
    }

    let req: ControlRequest = match serde_json::from_str(line.trim()) {
        Ok(r) => r,
        Err(err) => {
            let resp =
                serde_json::json!({ "ok": false, "error": format!("bad request JSON: {err}") });
            let _ = write_json_line_split(&mut writer, &resp).await;
            return;
        }
    };

    let resp = dispatch_request(req, &config_path, helper_dex.as_deref()).await;
    let _ = write_json_line_split(&mut writer, &resp).await;
}

async fn dispatch_request(
    req: ControlRequest,
    config_path: &Path,
    helper_dex: Option<&Path>,
) -> serde_json::Value {
    match req {
        ControlRequest::Status => match build_status_json(config_path) {
            Ok(data) => serde_json::json!({ "ok": true, "data": data }),
            Err(err) => serde_json::json!({ "ok": false, "error": format!("{err:#}") }),
        },
        ControlRequest::Reload => {
            if let Err(err) = RdpsConfig::load_or_default(config_path)
                .map_err(anyhow::Error::from)
                .and_then(|c| parse_shortcuts_from_config(&c).map(|_| ()))
            {
                return serde_json::json!({ "ok": false, "error": format!("{err:#}") });
            }
            send_self_sighup();
            serde_json::json!({ "ok": true, "message": "Reloaded rdpsd configuration" })
        }
        ControlRequest::Stop => {
            tokio::spawn(async {
                tokio::time::sleep(Duration::from_millis(80)).await;
                send_self_sigterm();
            });
            serde_json::json!({ "ok": true, "message": "Stopping rdpsd" })
        }
        ControlRequest::Probe => {
            let cfg = RdpsConfig::load_or_default(config_path).unwrap_or_default();
            let report = execute_probe_for_control(helper_dex, &cfg).await;
            serde_json::json!({ "ok": true, "output": report.format_human() })
        }
        ControlRequest::SetPassword { username, password } => {
            let user = username.trim();
            if user.is_empty() {
                return serde_json::json!({ "ok": false, "error": "username must not be empty" });
            }
            if password.chars().count() < 8 {
                return serde_json::json!({ "ok": false, "error": "password must be at least 8 characters" });
            }
            let hash = match compute_nt_hash(&password) {
                Ok(h) => h,
                Err(err) => return serde_json::json!({ "ok": false, "error": err.to_string() }),
            };
            let mut cfg = match RdpsConfig::load_or_default(config_path) {
                Ok(c) => c,
                Err(err) => return serde_json::json!({ "ok": false, "error": err.to_string() }),
            };
            cfg.username = user.to_string();
            cfg.nt_hash = hash;
            if let Err(err) = cfg.save_atomic_0600(config_path) {
                return serde_json::json!({ "ok": false, "error": err.to_string() });
            }
            send_self_sighup();
            serde_json::json!({ "ok": true, "message": "Credentials updated and reloaded" })
        }
        ControlRequest::SetConfig {
            canvas_mode,
            android_cursor,
            client_cursor,
            turn_screen_off,
            audio_enabled,
            autostart,
            port,
            fps,
            bitrate_kbps,
            input_backend,
            shortcut_back,
            shortcut_home,
            shortcut_recents,
            rotation_shortcut,
        } => {
            let mut cfg = match RdpsConfig::load_or_default(config_path) {
                Ok(c) => c,
                Err(err) => return serde_json::json!({ "ok": false, "error": err.to_string() }),
            };
            if let Some(m) = canvas_mode {
                match parse_canvas_mode_arg(&m) {
                    Ok(v) => cfg.canvas_mode = v,
                    Err(err) => return serde_json::json!({ "ok": false, "error": err.to_string() }),
                }
            }
            if let Some(v) = android_cursor {
                cfg.android_cursor = v;
            }
            if let Some(v) = client_cursor {
                cfg.client_cursor = v;
            }
            if let Some(v) = turn_screen_off {
                cfg.turn_screen_off = v;
            }
            if let Some(v) = audio_enabled {
                cfg.audio_enabled = v;
            }
            if let Some(v) = autostart {
                cfg.autostart = v;
            }
            if let Some(v) = port {
                cfg.port = v;
            }
            if let Some(v) = fps {
                cfg.fps = v;
            }
            if let Some(v) = bitrate_kbps {
                cfg.bitrate_kbps = v;
            }
            if let Some(ib) = input_backend {
                match parse_input_backend_arg(&ib) {
                    Ok(v) => cfg.input_backend = v,
                    Err(err) => return serde_json::json!({ "ok": false, "error": err.to_string() }),
                }
            }
            if let Some(s) = shortcut_back {
                cfg.shortcut_back = s;
            }
            if let Some(s) = shortcut_home {
                cfg.shortcut_home = s;
            }
            if let Some(s) = shortcut_recents {
                cfg.shortcut_recents = s;
            }
            if let Some(s) = rotation_shortcut {
                cfg.rotation_shortcut = s;
            }
            if let Err(err) = parse_shortcuts_from_config(&cfg) {
                return serde_json::json!({ "ok": false, "error": err.to_string() });
            }
            if let Err(err) = cfg.save_atomic_0600(config_path) {
                return serde_json::json!({ "ok": false, "error": err.to_string() });
            }
            send_self_sighup();
            serde_json::json!({ "ok": true, "message": "Configuration saved and reloaded" })
        }
        ControlRequest::ExportProfiles { host } => {
            let cfg = match RdpsConfig::load_or_default(config_path) {
                Ok(c) => c,
                Err(err) => return serde_json::json!({ "ok": false, "error": err.to_string() }),
            };
            let host_clean = host
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("127.0.0.1");
            let rdp_dst = Path::new("/sdcard/Download/android-rdps.rdp");
            let cer_dst = Path::new("/sdcard/Download/android-rdps.cer");
            let rdp_content = format!(
                "full address:s:{host_clean}:{port}\r\n\
                 username:s:{user}\r\n\
                 keyboardhook:i:2\r\n\
                 smart sizing:i:1\r\n\
                 desktopwidth:i:1280\r\n\
                 desktopheight:i:720\r\n\
                 audiomode:i:0\r\n\
                 screen mode id:i:1\r\n",
                port = cfg.port,
                user = cfg.username.trim(),
            );
            if let Err(err) = std::fs::write(rdp_dst, rdp_content) {
                return serde_json::json!({ "ok": false, "error": format!("write .rdp failed: {err}") });
            }
            if let Err(err) = ServerTlsIdentity::load_or_generate(&cfg.tls_cert, &cfg.tls_key) {
                return serde_json::json!({ "ok": false, "error": format!("load TLS cert failed: {err}") });
            }
            if let Err(err) = std::fs::copy(&cfg.tls_cert, cer_dst) {
                return serde_json::json!({ "ok": false, "error": format!("export .cer failed: {err}") });
            }
            serde_json::json!({ "ok": true, "message": "Exported to /sdcard/Download/android-rdps.rdp & .cer" })
        }
    }
}

async fn write_json_line(stream: &mut TcpStream, value: &serde_json::Value) -> std::io::Result<()> {
    let mut s = serde_json::to_string(value).unwrap_or_else(|_| "{\"ok\":false}".to_string());
    s.push('\n');
    stream.write_all(s.as_bytes()).await?;
    stream.flush().await
}

async fn write_json_line_split(
    writer: &mut tokio::net::tcp::OwnedWriteHalf,
    value: &serde_json::Value,
) -> std::io::Result<()> {
    let mut s = serde_json::to_string(value).unwrap_or_else(|_| "{\"ok\":false}".to_string());
    s.push('\n');
    writer.write_all(s.as_bytes()).await?;
    writer.flush().await
}

#[cfg(unix)]
fn send_self_sighup() {
    // SAFETY: Delivering SIGHUP to our own process triggers the supervisor's reload handler.
    unsafe {
        let _ = libc::kill(libc::getpid(), libc::SIGHUP);
    }
}

#[cfg(not(unix))]
fn send_self_sighup() {}

#[cfg(unix)]
fn send_self_sigterm() {
    // SAFETY: Delivering SIGTERM to our own process triggers clean supervisor shutdown.
    unsafe {
        let _ = libc::kill(libc::getpid(), libc::SIGTERM);
    }
}

#[cfg(not(unix))]
fn send_self_sigterm() {}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn verify_peer_uid(peer: SocketAddr) -> Result<u32, String> {
    let peer_uid = lookup_loopback_peer_uid(peer.ip(), peer.port(), LOCAL_CONTROL_PORT)
        .ok_or_else(|| format!("unable to resolve kernel UID for peer port {}", peer.port()))?;
    if peer_uid == 0 || peer_uid == 2000 {
        return Ok(peer_uid);
    }
    if let Some(mgr_uid) = resolve_manager_app_uid()
        && peer_uid == mgr_uid
    {
        return Ok(peer_uid);
    }
    Err(format!(
        "peer uid {peer_uid} is not authorized (expected root, shell, or {MANAGER_PACKAGE})"
    ))
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn verify_peer_uid(_peer: SocketAddr) -> Result<u32, String> {
    Ok(0)
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn lookup_loopback_peer_uid(peer_ip: IpAddr, peer_port: u16, local_port: u16) -> Option<u32> {
    let target_local = match peer_ip {
        IpAddr::V4(_) => format!("0100007F:{peer_port:04X}"),
        IpAddr::V6(_) => format!("00000000000000000000000001000000:{peer_port:04X}"),
    };
    let target_rem_v4 = format!("0100007F:{local_port:04X}");
    let target_rem_v6 = format!("00000000000000000000000001000000:{local_port:04X}");
    let target_rem_v4_mapped = format!("0000000000000000FFFF00000100007F:{local_port:04X}");
    let target_local_v4_mapped = format!("0000000000000000FFFF00000100007F:{peer_port:04X}");

    for proc_path in ["/proc/net/tcp", "/proc/net/tcp6"] {
        let Ok(raw) = std::fs::read_to_string(proc_path) else {
            continue;
        };
        if let Some(uid) = parse_proc_net_tcp_uid(
            &raw,
            &[&target_local, &target_local_v4_mapped],
            &[&target_rem_v4, &target_rem_v6, &target_rem_v4_mapped],
        ) {
            return Some(uid);
        }
    }
    None
}

#[cfg_attr(not(any(target_os = "linux", target_os = "android")), allow(dead_code))]
fn parse_proc_net_tcp_uid(raw: &str, local_matches: &[&str], rem_matches: &[&str]) -> Option<u32> {
    for line in raw.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 8 {
            continue;
        }
        if local_matches.contains(&cols[1])
            && rem_matches.contains(&cols[2])
            && let Ok(uid) = cols[7].parse::<u32>()
        {
            return Some(uid);
        }
    }
    None
}

#[cfg_attr(not(any(target_os = "linux", target_os = "android")), allow(dead_code))]
fn parse_manager_uid_from_packages_list(raw: &str) -> Option<u32> {
    for line in raw.lines() {
        let mut cols = line.split_whitespace();
        if cols.next() == Some(MANAGER_PACKAGE)
            && let Some(uid_str) = cols.next()
            && let Ok(uid) = uid_str.parse::<u32>()
        {
            return Some(uid);
        }
    }
    None
}

#[cfg_attr(not(any(target_os = "linux", target_os = "android")), allow(dead_code))]
fn parse_manager_uid_from_pm_output(raw: &str) -> Option<u32> {
    for line in raw.lines() {
        if line.contains(MANAGER_PACKAGE)
            && let Some(pos) = line.find("uid:")
        {
            let rest = &line[pos + 4..];
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(uid) = digits.parse::<u32>() {
                return Some(uid);
            }
        }
    }
    None
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn resolve_manager_app_uid() -> Option<u32> {
    if let Ok(raw) = std::fs::read_to_string("/data/system/packages.list")
        && let Some(uid) = parse_manager_uid_from_packages_list(&raw)
    {
        return Some(uid);
    }
    if let Ok(out) = StdCommand::new("/system/bin/pm")
        .args(["list", "packages", "-U", MANAGER_PACKAGE])
        .output()
        && out.status.success()
    {
        let text = String::from_utf8_lossy(&out.stdout);
        return parse_manager_uid_from_pm_output(&text);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_net_tcp_and_packages_uid() {
        let tcp = "\
  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0100007F:9F12 0100007F:0D3E 01 00000000:00000000 00:00000000 00000000 10150        0 12345 1 0
";
        assert_eq!(
            parse_proc_net_tcp_uid(tcp, &["0100007F:9F12"], &["0100007F:0D3E"]),
            Some(10150)
        );
        assert_eq!(
            parse_manager_uid_from_packages_list(
                "com.androidrdps.manager 10150 0 /data/user/0/com.androidrdps.manager default"
            ),
            Some(10150)
        );
        assert_eq!(
            parse_manager_uid_from_pm_output("package:com.androidrdps.manager uid:10150\n"),
            Some(10150)
        );
    }
}
