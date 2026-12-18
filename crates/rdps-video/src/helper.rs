use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use rdps_common::{HelperProbeReport, HelperUidPolicy};
use tokio::process::Command;
use tokio::time::timeout;

pub const SHELL_UID: u32 = 2000;
pub const RUNTIME_STAGING_DIR: &str = "/data/local/tmp/rdpsd";

/// Runs `rdps-helper` in `--probe` mode under the configured UID policy (`auto` tries `shell`
/// UID 2000 first, falling back to `root` UID 0 if needed), returning `(spawn_mode, report)`.
pub async fn run_helper_probe(
    helper_dex: &Path,
    uid_policy: HelperUidPolicy,
    allow_software_encoder: bool,
) -> Result<(String, HelperProbeReport)> {
    if !helper_dex.exists() {
        bail!("helper dex not found at {}", helper_dex.display());
    }

    let staged_dex = stage_helper_dex_for_runtime(helper_dex)?;

    let attempts: Vec<(&str, bool)> = match uid_policy {
        HelperUidPolicy::Auto => vec![("shell(uid=2000)", true), ("root(uid=0)", false)],
        HelperUidPolicy::Shell => vec![("shell(uid=2000)", true)],
        HelperUidPolicy::Root => vec![("root(uid=0)", false)],
    };

    let mut errors = Vec::new();
    for (label, drop_to_shell) in attempts {
        match spawn_probe_once(&staged_dex, drop_to_shell, allow_software_encoder).await {
            Ok(report) => return Ok((label.to_string(), report)),
            Err(err) => {
                errors.push(format!("{label}: {err:#}"));
            }
        }
    }

    bail!("all helper spawn attempts failed: {}", errors.join(" | "))
}

/// Copies `rdps-helper.dex` into `/data/local/tmp/rdpsd/rdps-helper.dex` owned by `root:shell`
/// (`0750` dir, `0640` file) when running as root on Android so UID 2000 (`shell`) can load
/// `CLASSPATH` even when the source module lives inside `/data/adb` (`0700 root:root`).
pub(crate) fn stage_helper_dex_for_runtime(source_dex: &Path) -> Result<PathBuf> {
    #[cfg(target_os = "android")]
    {
        use std::fs;
        use std::os::unix::fs::PermissionsExt;

        let euid = unsafe { libc::geteuid() };
        if euid == 0 {
            let dir = Path::new(RUNTIME_STAGING_DIR);
            fs::create_dir_all(dir)
                .with_context(|| format!("failed to create {}", dir.display()))?;
            let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o750));
            chown_path(dir, 0, SHELL_UID);

            let dst = dir.join("rdps-helper.dex");
            if source_dex != dst {
                fs::copy(source_dex, &dst).with_context(|| {
                    format!(
                        "failed to stage {} -> {}",
                        source_dex.display(),
                        dst.display()
                    )
                })?;
            }
            let _ = fs::set_permissions(&dst, fs::Permissions::from_mode(0o640));
            chown_path(&dst, 0, SHELL_UID);
            // Restore SELinux label (`u:object_r:shell_data_file:s0`) silently so `u:r:shell:s0` (UID 2000) can mmap the dex under Enforcing SELinux.
            let _ = std::process::Command::new("/system/bin/restorecon")
                .args(["-RF", RUNTIME_STAGING_DIR])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
            return Ok(dst);
        }
    }
    Ok(source_dex.to_path_buf())
}

#[cfg(target_os = "android")]
pub(crate) fn chown_path(path: &Path, uid: u32, gid: u32) {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    if let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) {
        // SAFETY: `c_path` is a valid NUL-terminated path.
        unsafe {
            let _ = libc::chown(c_path.as_ptr(), uid, gid);
        }
    }
}

async fn spawn_probe_once(
    dex_path: &Path,
    #[cfg_attr(not(unix), allow(unused_variables))] drop_to_shell: bool,
    allow_software_encoder: bool,
) -> Result<HelperProbeReport> {
    let app_process = if Path::new("/system/bin/app_process64").exists() {
        "/system/bin/app_process64"
    } else {
        "/system/bin/app_process"
    };

    if !Path::new(app_process).exists() {
        bail!("{app_process} not found (not running on an Android device/emulator)");
    }

    // When dropping to `u:r:shell:s0`, `/system/bin/sh` (`shell_exec`) is the mandatory SELinux
    // domain entrypoint; `sh -c 'exec "$@"'` transitions cleanly into `u:r:shell:s0` and replaces
    // itself in-place with `app_process` (`execute_no_trans`), preserving PID and PDEATHSIG.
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
        .arg("--probe");

    if allow_software_encoder {
        cmd.arg("--allow-sw");
    }

    #[cfg(unix)]
    unsafe {
        cmd.pre_exec(move || configure_child_process(drop_to_shell));
    }

    let output = timeout(Duration::from_secs(20), cmd.output())
        .await
        .context("rdps-helper --probe timed out after 20s")?
        .context("failed to execute app_process")?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    if !output.status.success() {
        bail!(
            "app_process exited with {}: stdout='{}', stderr='{}'",
            output.status,
            stdout.trim(),
            stderr.trim()
        );
    }

    // Extract the JSON marker line (`RDPS_PROBE_JSON:{...}`) so incidental ART warnings on stdout don't break parsing.
    let json_payload = stdout
        .lines()
        .find_map(|line| line.strip_prefix("RDPS_PROBE_JSON:"))
        .unwrap_or_else(|| stdout.trim());

    serde_json::from_str::<HelperProbeReport>(json_payload).with_context(|| {
        format!(
            "failed to parse helper probe JSON (stdout='{}', stderr='{}')",
            stdout.trim(),
            stderr.trim()
        )
    })
}

#[cfg(unix)]
pub(crate) fn configure_child_process(drop_to_shell: bool) -> std::io::Result<()> {
    // SAFETY: Async-signal-safe syscalls inside forked child before execve.
    unsafe {
        if drop_to_shell && libc::geteuid() == 0 {
            // Best-effort SELinux exec domain transition to `u:r:shell:s0` while still uid 0.
            let attr_path = b"/proc/self/attr/exec\0";
            let shell_ctx = b"u:r:shell:s0\0";
            let fd = libc::open(attr_path.as_ptr().cast(), libc::O_WRONLY);
            if fd >= 0 {
                let _ = libc::write(fd, shell_ctx.as_ptr().cast(), shell_ctx.len() - 1);
                let _ = libc::close(fd);
            }

            // Standard Android `shell` supplementary groups: shell, input, log, sdcard_rw, sdcard_r, inet, readproc.
            let groups: [libc::gid_t; 7] = [2000, 1004, 1007, 1015, 1028, 3003, 3009];
            let _ = libc::setgroups(groups.len() as _, groups.as_ptr());

            if libc::setgid(SHELL_UID) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::setuid(SHELL_UID) != 0 {
                return Err(std::io::Error::last_os_error());
            }
        }

        // CRITICAL: Must set PR_SET_PDEATHSIG *after* setuid(), because Linux clears pdeath_signal on uid change!
        // Use SIGTERM (not SIGKILL) so ART runs `rdps-helper`'s JVM shutdown hook to remove the
        // SurfaceFlinger cursor overlay and restore physical display power/rotation even if `rdpsd`
        // crashes or is forcefully killed.
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            let _ = libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM, 0, 0, 0);
        }
    }
    Ok(())
}
