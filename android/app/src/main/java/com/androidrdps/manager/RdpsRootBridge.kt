package com.androidrdps.manager

import org.json.JSONObject
import java.io.BufferedReader
import java.io.InputStreamReader
import java.io.OutputStreamWriter
import java.net.Inet4Address
import java.net.InetSocketAddress
import java.net.NetworkInterface
import java.net.Socket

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
    val fps: Int = 0,
    val bitrateKbps: Int = 0,
    val inputBackend: String = "auto",
    val shortcutBack: String = "Esc|Alt+Left|F1",
    val shortcutHome: String = "Win|Ctrl+Alt+H|Alt+Home|F2",
    val shortcutRecents: String = "Menu|Ctrl+Alt+Tab|Alt+Up|F3",
    val rotationShortcut: String = "Ctrl+Alt+Shift+R|F4",
    val tlsSha256: String = "",
    val tlsSha1: String = "",
    val localIpv4: String = "127.0.0.1",
    val controlChannel: String = "",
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
    private const val LOCAL_RPC_HOST = "127.0.0.1"
    private const val LOCAL_RPC_PORT = 3390

    fun fetchStatus(): RdpsStatusSnapshot {
        val localIp = detectLocalIpv4()

        // Priority 1: Local loopback control RPC (works without Root on ADB/Shizuku/Emulator & Rooted devices).
        val rpc = callLocalRpc(JSONObject().put("op", "status"), readTimeoutMs = 3000)
        if (rpc != null && rpc.optBoolean("ok", false)) {
            val data = rpc.optJSONObject("data")
            if (data != null) {
                return parseStatusJson(data, localIp, "本机控制通道 (免 Root)")
            }
        }

        // Priority 2: Root `su` fallback (required when daemon is stopped or local RPC unreachable).
        val res = runRoot("$RDPSD_BIN --status --json --config $RDPSD_CFG")
        if (!res.ok || res.stdout.isBlank()) {
            val errDetail = res.stderr.ifBlank { res.stdout.ifBlank { "rdpsd 未运行且无 Root 权限" } }
            val friendly = if (errDetail.contains("Permission denied", ignoreCase = true)
                || errDetail.contains("error=13")
                || errDetail.contains("Cannot run program")
            ) {
                "服务未运行且未获 Root 权限。Root 机请在 KernelSU/SukiSU/APatch/Magisk 中授权；免 Root 机请通过 ADB 启动 rdpsd 后点右上角「刷新」。"
            } else {
                errDetail
            }
            return RdpsStatusSnapshot(
                localIpv4 = localIp,
                rawError = friendly,
            )
        }
        return try {
            parseStatusJson(JSONObject(res.stdout), localIp, "Root (su)")
        } catch (t: Throwable) {
            RdpsStatusSnapshot(localIpv4 = localIp, rawError = t.message)
        }
    }

    fun startDaemon(): CmdResult {
        // If already reachable via local RPC, report running cleanly.
        val rpc = callLocalRpc(JSONObject().put("op", "status"), readTimeoutMs = 1500)
        if (rpc != null && rpc.optBoolean("ok", false)) {
            return CmdResult(true, "rdpsd 已在运行中", "")
        }
        val res = runRoot("$RDPSD_BIN --daemon --config $RDPSD_CFG")
        if (!res.ok) {
            return CmdResult(
                false,
                res.stdout,
                "免 Root 无法冷启动后台进程；请通过 ADB 运行 scripts\\start-noroot-adb.ps1 启动，或在 Root 管理器中授予本应用权限。",
            )
        }
        return res
    }

    fun stopDaemon(): CmdResult {
        val rpc = callLocalRpc(JSONObject().put("op", "stop"), readTimeoutMs = 3000)
        if (rpc != null) {
            return rpcToCmdResult(rpc)
        }
        return runRoot("$RDPSD_BIN --stop --config $RDPSD_CFG")
    }

    fun reloadDaemon(): CmdResult {
        val rpc = callLocalRpc(JSONObject().put("op", "reload"), readTimeoutMs = 3000)
        if (rpc != null) {
            return rpcToCmdResult(rpc)
        }
        return runRoot("$RDPSD_BIN --reload --config $RDPSD_CFG")
    }

    fun runProbe(): CmdResult {
        val rpc = callLocalRpc(JSONObject().put("op", "probe"), readTimeoutMs = 15000)
        if (rpc != null) {
            val ok = rpc.optBoolean("ok", false)
            val out = rpc.optString("output", rpc.optString("message", ""))
            val err = rpc.optString("error", "")
            return CmdResult(ok, out, err)
        }
        return runRoot("$RDPSD_BIN --probe --allow-sw --config $RDPSD_CFG")
    }

    fun setPassword(username: String, password: String): CmdResult {
        val req = JSONObject()
            .put("op", "set_password")
            .put("username", username.trim())
            .put("password", password)
        val rpc = callLocalRpc(req, readTimeoutMs = 4000)
        if (rpc != null) {
            return rpcToCmdResult(rpc)
        }
        val safeUser = shellSingleQuote(username.trim())
        return runRoot(
            "$RDPSD_BIN --set-password --user $safeUser --config $RDPSD_CFG",
            stdinText = "$password\n",
        )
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
        val safeFps = if (fps == 0) 0 else fps.coerceIn(1, 120)
        val safeBitrate = if (bitrateKbps == 0) 0 else bitrateKbps.coerceIn(200, 100000)
        val req = JSONObject()
            .put("op", "set_config")
            .put("canvas_mode", canvasMode)
            .put("android_cursor", androidCursor)
            .put("client_cursor", clientCursor)
            .put("turn_screen_off", turnScreenOff)
            .put("autostart", autostart)
            .put("port", port.coerceIn(1, 65535))
            .put("fps", safeFps)
            .put("bitrate_kbps", safeBitrate)
            .put("input_backend", inputBackend)
            .put("shortcut_back", shortcutBack)
            .put("shortcut_home", shortcutHome)
            .put("shortcut_recents", shortcutRecents)
            .put("rotation_shortcut", rotationShortcut)
        val rpc = callLocalRpc(req, readTimeoutMs = 4000)
        if (rpc != null) {
            return rpcToCmdResult(rpc)
        }

        val cmd = buildString {
            append(RDPSD_BIN)
            append(" --config ").append(RDPSD_CFG)
            append(" --set-canvas-mode ").append(shellSingleQuote(canvasMode))
            append(" --set-android-cursor ").append(androidCursor)
            append(" --set-client-cursor ").append(clientCursor)
            append(" --set-turn-screen-off ").append(turnScreenOff)
            append(" --set-autostart ").append(autostart)
            append(" --set-port ").append(port.coerceIn(1, 65535))
            append(" --set-fps ").append(safeFps)
            append(" --set-bitrate ").append(safeBitrate)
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
        val req = JSONObject()
            .put("op", "export_profiles")
            .put("host", hostIp.ifBlank { "127.0.0.1" })
        val rpc = callLocalRpc(req, readTimeoutMs = 4000)
        if (rpc != null) {
            return rpcToCmdResult(rpc)
        }
        val rdpPath = "/sdcard/Download/android-rdps.rdp"
        val cerPath = "/sdcard/Download/android-rdps.cer"
        val host = shellSingleQuote(hostIp.ifBlank { "127.0.0.1" })
        return runRoot(
            "$RDPSD_BIN --export-rdp $rdpPath --export-rdp-host $host --config $RDPSD_CFG && " +
                "$RDPSD_BIN --export-cert $cerPath --config $RDPSD_CFG"
        )
    }

    private fun parseStatusJson(
        j: JSONObject,
        localIp: String,
        channel: String,
    ): RdpsStatusSnapshot {
        return RdpsStatusSnapshot(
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
            controlChannel = channel,
        )
    }

    private fun callLocalRpc(payload: JSONObject, readTimeoutMs: Int): JSONObject? {
        return try {
            Socket().use { sock ->
                sock.connect(InetSocketAddress(LOCAL_RPC_HOST, LOCAL_RPC_PORT), 600)
                sock.soTimeout = readTimeoutMs
                val writer = OutputStreamWriter(sock.getOutputStream(), Charsets.UTF_8)
                writer.write(payload.toString())
                writer.write("\n")
                writer.flush()
                val reader = BufferedReader(InputStreamReader(sock.getInputStream(), Charsets.UTF_8))
                val line = reader.readLine() ?: return null
                JSONObject(line)
            }
        } catch (_: Throwable) {
            null
        }
    }

    private fun rpcToCmdResult(rpc: JSONObject): CmdResult {
        val ok = rpc.optBoolean("ok", false)
        return CmdResult(
            ok = ok,
            stdout = rpc.optString("message", ""),
            stderr = rpc.optString("error", ""),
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
