package com.androidrdps.manager

import org.json.JSONObject
import java.io.BufferedReader
import java.io.InputStreamReader
import java.net.Inet4Address
import java.net.NetworkInterface

data class RdpsStatusSnapshot(
    val running: Boolean = false,
    val pid: Int? = null,
    val bindAddr: String = "0.0.0.0",
    val port: Int = 3389,
    val username: String = "android",
    val autostart: Boolean = true,
    val credentialsConfigured: Boolean = false,
    val canvasMode: String = "device",
    val androidCursor: Boolean = true,
    val clientCursor: Boolean = true,
    val turnScreenOff: Boolean = false,
    val fps: Int = 30,
    val bitrateKbps: Int = 16000,
    val inputBackend: String = "auto",
    val shortcutBack: String = "Esc|Alt+Left|F1",
    val shortcutHome: String = "Win|Ctrl+Alt+H|Alt+Home|F2",
    val shortcutRecents: String = "Menu|Ctrl+Alt+Tab|Alt+Up|F3",
    val rotationShortcut: String = "Ctrl+Alt+Shift+R|F4",
    val tlsSha256: String = "",
    val tlsSha1: String = "",
    val localIpv4: String = "127.0.0.1",
    val rawError: String? = null,
)

data class CmdResult(
    val ok: Boolean,
    val stdout: String,
    val stderr: String,
)

object RdpsRootBridge {
    private const val RDPSD_BIN = "/data/adb/modules/rdpsd/bin/rdpsd"
    private const val RDPSD_CFG = "/data/adb/rdpsd/rdpsd.toml"

    fun fetchStatus(): RdpsStatusSnapshot {
        val localIp = detectLocalIpv4()
        val res = runRoot("$RDPSD_BIN --status --json --config $RDPSD_CFG")
        if (!res.ok || res.stdout.isBlank()) {
            val errDetail = res.stderr.ifBlank { res.stdout.ifBlank { "rdpsd --status failed" } }
            val friendly = if (errDetail.contains("Permission denied", ignoreCase = true)
                || errDetail.contains("error=13")
                || errDetail.contains("Cannot run program")
            ) {
                "未获取到 Root 权限（请在 KernelSU / SukiSU / APatch / Magisk 中授权本应用；AOSP 模拟器请使用 adb 调试）\n$errDetail"
            } else {
                errDetail
            }
            return RdpsStatusSnapshot(
                localIpv4 = localIp,
                rawError = friendly,
            )
        }
        return try {
            val j = JSONObject(res.stdout)
            RdpsStatusSnapshot(
                running = j.optBoolean("running", false),
                pid = if (j.isNull("pid")) null else j.optInt("pid"),
                bindAddr = j.optString("bind_addr", "0.0.0.0"),
                port = j.optInt("port", 3389),
                username = j.optString("username", "android"),
                autostart = j.optBoolean("autostart", true),
                credentialsConfigured = j.optBoolean("credentials_configured", false),
                canvasMode = j.optString("canvas_mode", "device"),
                androidCursor = j.optBoolean("android_cursor", true),
                clientCursor = j.optBoolean("client_cursor", true),
                turnScreenOff = j.optBoolean("turn_screen_off", false),
                fps = j.optInt("fps", 30),
                bitrateKbps = j.optInt("bitrate_kbps", 16000),
                inputBackend = j.optString("input_backend", "auto"),
                shortcutBack = j.optString("shortcut_back", "Esc|Alt+Left|F1"),
                shortcutHome = j.optString("shortcut_home", "Win|Ctrl+Alt+H|Alt+Home|F2"),
                shortcutRecents = j.optString("shortcut_recents", "Menu|Ctrl+Alt+Tab|Alt+Up|F3"),
                rotationShortcut = j.optString("rotation_shortcut", "Ctrl+Alt+Shift+R|F4"),
                tlsSha256 = if (j.isNull("sha256_fingerprint")) "" else j.optString("sha256_fingerprint", ""),
                tlsSha1 = if (j.isNull("sha1_fingerprint")) "" else j.optString("sha1_fingerprint", ""),
                localIpv4 = localIp,
            )
        } catch (t: Throwable) {
            RdpsStatusSnapshot(localIpv4 = localIp, rawError = t.message)
        }
    }

    fun startDaemon(): CmdResult = runRoot("$RDPSD_BIN --daemon --config $RDPSD_CFG")

    fun stopDaemon(): CmdResult = runRoot("$RDPSD_BIN --stop --config $RDPSD_CFG")

    fun reloadDaemon(): CmdResult = runRoot("$RDPSD_BIN --reload --config $RDPSD_CFG")

    fun runProbe(): CmdResult = runRoot("$RDPSD_BIN --probe --allow-sw --config $RDPSD_CFG")

    fun setPassword(username: String, password: String): CmdResult {
        val safeUser = shellSingleQuote(username.trim())
        // Password is delivered strictly via stdin pipe; never appears on argv/ps.
        return runRoot("$RDPSD_BIN --set-password --user $safeUser --config $RDPSD_CFG", stdinText = "$password\n")
    }

    fun saveSettings(
        canvasMode: String,
        androidCursor: Boolean,
        clientCursor: Boolean,
        turnScreenOff: Boolean,
        autostart: Boolean,
        port: Int,
        fps: Int,
        bitrateKbps: Int,
        inputBackend: String,
        shortcutBack: String,
        shortcutHome: String,
        shortcutRecents: String,
        rotationShortcut: String,
    ): CmdResult {
        val cmd = buildString {
            append(RDPSD_BIN)
            append(" --config ").append(RDPSD_CFG)
            append(" --set-canvas-mode ").append(shellSingleQuote(canvasMode))
            append(" --set-android-cursor ").append(androidCursor)
            append(" --set-client-cursor ").append(clientCursor)
            append(" --set-turn-screen-off ").append(turnScreenOff)
            append(" --set-autostart ").append(autostart)
            append(" --set-port ").append(port.coerceIn(1, 65535))
            append(" --set-fps ").append(fps.coerceIn(1, 120))
            append(" --set-bitrate ").append(bitrateKbps.coerceIn(200, 100000))
            append(" --set-input-backend ").append(shellSingleQuote(inputBackend))
            append(" --set-shortcut-back ").append(shellSingleQuote(shortcutBack))
            append(" --set-shortcut-home ").append(shellSingleQuote(shortcutHome))
            append(" --set-shortcut-recents ").append(shellSingleQuote(shortcutRecents))
            append(" --set-rotation-shortcut ").append(shellSingleQuote(rotationShortcut))
        }
        val saveRes = runRoot(cmd)
        if (!saveRes.ok) return saveRes
        runRoot("$RDPSD_BIN --reload --config $RDPSD_CFG")
        return saveRes
    }

    fun exportProfiles(hostIp: String): CmdResult {
        val rdpPath = "/sdcard/Download/android-rdps.rdp"
        val cerPath = "/sdcard/Download/android-rdps.cer"
        val host = shellSingleQuote(hostIp.ifBlank { "127.0.0.1" })
        return runRoot(
            "$RDPSD_BIN --export-rdp $rdpPath --export-rdp-host $host --config $RDPSD_CFG && " +
                "$RDPSD_BIN --export-cert $cerPath --config $RDPSD_CFG"
        )
    }

    private fun runRoot(command: String, stdinText: String? = null): CmdResult {
        // Support Magisk, KernelSU, KernelSU Next, SukiSU, APatch (`su -c`), plus AOSP userdebug (`su 0 sh -c`).
        val candidates = listOf(
            listOf("su", "-c", command),
            listOf("/data/adb/ksu/bin/su", "-c", command),
            listOf("/data/adb/ap/bin/su", "-c", command),
            listOf("/sbin/su", "-c", command),
            listOf("/debug_ramdisk/su", "-c", command),
            listOf("su", "0", "sh", "-c", command),
        )
        var lastFailure = CmdResult(false, "", "su execution failed")
        for (argv in candidates) {
            val res = execCmd(argv, stdinText)
            if (res.ok) return res
            // If binary ran and returned non-zero from rdpsd itself (not usage/not-found/permission error), return it.
            val err = res.stderr
            val isSuWrapperErr = err.contains("Cannot run program")
                || err.contains("No such file")
                || err.contains("usage: su")
                || err.contains("Permission denied")
            if (!isSuWrapperErr) {
                return res
            }
            lastFailure = res
        }
        return lastFailure
    }

    private fun execCmd(argv: List<String>, stdinText: String?): CmdResult {
        return try {
            val proc = ProcessBuilder(argv).start()
            if (stdinText != null) {
                proc.outputStream.bufferedWriter().use { w ->
                    w.write(stdinText)
                    w.flush()
                }
            } else {
                proc.outputStream.close()
            }
            val out = BufferedReader(InputStreamReader(proc.inputStream)).readText()
            val err = BufferedReader(InputStreamReader(proc.errorStream)).readText()
            val code = proc.waitFor()
            CmdResult(code == 0, out.trim(), err.trim())
        } catch (t: Throwable) {
            CmdResult(false, "", t.message ?: "exec failed")
        }
    }

    private fun shellSingleQuote(raw: String): String =
        "'" + raw.replace("'", "'\"'\"'") + "'"

    private fun detectLocalIpv4(): String {
        return try {
            NetworkInterface.getNetworkInterfaces().toList()
                .filter { it.isUp && !it.isLoopback }
                .flatMap { it.inetAddresses.toList() }
                .filterIsInstance<Inet4Address>()
                .firstOrNull { !it.isLoopbackAddress }
                ?.hostAddress ?: "127.0.0.1"
        } catch (_: Throwable) {
            "127.0.0.1"
        }
    }
}
