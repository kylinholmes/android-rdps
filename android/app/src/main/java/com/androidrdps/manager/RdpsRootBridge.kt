package com.androidrdps.manager

import android.content.Context
import org.json.JSONObject
import java.io.BufferedReader
import java.io.File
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
    val audioEnabled: Boolean = true,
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
    val shizukuStatus: ShizukuStatus = ShizukuStatus.NOT_AVAILABLE,
    val rawError: String? = null,
)

data class CmdResult(
    val ok: Boolean,
    val stdout: String,
    val stderr: String,
)

object RdpsRootBridge {
    private const val MODULE_RDPSD_BIN = "/data/adb/modules/rdpsd/bin/rdpsd"
    private const val MODULE_RDPSD_CFG = "/data/adb/rdpsd/rdpsd.toml"
    private const val STANDALONE_DIR = "/data/local/tmp/rdpsd"
    private const val STANDALONE_BIN = "$STANDALONE_DIR/rdpsd"
    private const val STANDALONE_DEX = "$STANDALONE_DIR/rdps-helper.dex"
    private const val STANDALONE_CFG = "$STANDALONE_DIR/rdpsd.toml"
    private const val LOCAL_RPC_HOST = "127.0.0.1"
    private const val LOCAL_RPC_PORT = 3390

    fun fetchStatus(context: Context): RdpsStatusSnapshot {
        val localIp = detectLocalIpv4()
        val shizuku = ShizukuBridge.queryStatus()

        // Priority 1: Local loopback control RPC (instant, works regardless of how rdpsd started).
        val rpc = callLocalRpc(JSONObject().put("op", "status"), readTimeoutMs = 3000)
        if (rpc != null && rpc.optBoolean("ok", false)) {
            val data = rpc.optJSONObject("data")
            if (data != null) {
                val ch = if (shizuku == ShizukuStatus.READY) "Shizuku 免 Root · 本机通道" else "本机控制通道 (免 Root)"
                return parseStatusJson(data, localIp, ch, shizuku)
            }
        }

        // Priority 2: Shizuku UserService (zero-PC standalone non-root control even while stopped).
        if (shizuku == ShizukuStatus.READY) {
            val res = ShizukuBridge.execRdpsd(context, listOf("--status", "--json"))
            if (res.ok && res.stdout.isNotBlank()) {
                return try {
                    parseStatusJson(JSONObject(res.stdout), localIp, "Shizuku (免 Root)", shizuku)
                } catch (t: Throwable) {
                    RdpsStatusSnapshot(localIpv4 = localIp, shizukuStatus = shizuku, rawError = t.message)
                }
            }
            return RdpsStatusSnapshot(
                localIpv4 = localIp,
                controlChannel = "Shizuku (免 Root)",
                shizukuStatus = shizuku,
                rawError = res.stderr.ifBlank { res.stdout.ifBlank { null } },
            )
        }

        // Priority 3: Root `su` (Magisk / KernelSU / SukiSU / APatch — supports module OR standalone APK).
        val rootStatus = runRootRdpsd(context, "--status --json")
        if (rootStatus.ok && rootStatus.stdout.isNotBlank()) {
            return try {
                parseStatusJson(JSONObject(rootStatus.stdout), localIp, "Root (su)", shizuku)
            } catch (t: Throwable) {
                RdpsStatusSnapshot(localIpv4 = localIp, shizukuStatus = shizuku, rawError = t.message)
            }
        }

        // If Shizuku is running and just waiting for 1-tap user authorization, let the Hero card
        // present the clean "授权 Shizuku" CTA without an alarming error banner.
        if (shizuku == ShizukuStatus.NEED_PERMISSION) {
            return RdpsStatusSnapshot(
                localIpv4 = localIp,
                controlChannel = "等待 Shizuku 授权",
                shizukuStatus = shizuku,
                rawError = null,
            )
        }

        return RdpsStatusSnapshot(
            localIpv4 = localIp,
            shizukuStatus = shizuku,
            rawError = "服务未运行。免 Root 手机请先在 Shizuku 中启动服务后回到本应用一键开启；Root 手机请在 KernelSU / SukiSU / APatch / Magisk 中授予本应用权限。",
        )
    }

    fun startDaemon(context: Context): CmdResult {
        val rpc = callLocalRpc(JSONObject().put("op", "status"), readTimeoutMs = 1200)
        if (rpc != null && rpc.optBoolean("ok", false)) {
            return CmdResult(true, "rdpsd 已在运行中", "")
        }

        val shizuku = ShizukuBridge.queryStatus()
        if (shizuku == ShizukuStatus.READY) {
            val res = ShizukuBridge.execRdpsd(context, listOf("--daemon"))
            if (res.ok) {
                Thread.sleep(250)
            }
            return res
        }

        val rootRes = runRootRdpsd(context, "--daemon")
        if (rootRes.ok) {
            Thread.sleep(250)
            return rootRes
        }

        val hint = when (shizuku) {
            ShizukuStatus.NEED_PERMISSION -> "请先点击「授权 Shizuku」允许免 Root 权限"
            ShizukuStatus.NOT_AVAILABLE -> "未检测到运行中的 Shizuku 或 Root 权限，请先启动 Shizuku 后再点启动服务"
            ShizukuStatus.READY -> rootRes.stderr
        }
        return CmdResult(false, rootRes.stdout, hint)
    }

    fun stopDaemon(context: Context): CmdResult {
        val rpc = callLocalRpc(JSONObject().put("op", "stop"), readTimeoutMs = 3000)
        if (rpc != null) {
            Thread.sleep(300)
            return rpcToCmdResult(rpc)
        }
        if (ShizukuBridge.queryStatus() == ShizukuStatus.READY) {
            return ShizukuBridge.execRdpsd(context, listOf("--stop"))
        }
        return runRootRdpsd(context, "--stop")
    }

    fun reloadDaemon(context: Context): CmdResult {
        val rpc = callLocalRpc(JSONObject().put("op", "reload"), readTimeoutMs = 3000)
        if (rpc != null) {
            return rpcToCmdResult(rpc)
        }
        if (ShizukuBridge.queryStatus() == ShizukuStatus.READY) {
            return ShizukuBridge.execRdpsd(context, listOf("--reload"))
        }
        return runRootRdpsd(context, "--reload")
    }

    fun runProbe(context: Context): CmdResult {
        val rpc = callLocalRpc(JSONObject().put("op", "probe"), readTimeoutMs = 15000)
        if (rpc != null) {
            val ok = rpc.optBoolean("ok", false)
            val out = rpc.optString("output", rpc.optString("message", ""))
            val err = rpc.optString("error", "")
            return CmdResult(ok, out, err)
        }
        if (ShizukuBridge.queryStatus() == ShizukuStatus.READY) {
            return ShizukuBridge.execRdpsd(context, listOf("--probe", "--allow-sw"))
        }
        return runRootRdpsd(context, "--probe --allow-sw")
    }

    fun setPassword(context: Context, username: String, password: String): CmdResult {
        val req = JSONObject()
            .put("op", "set_password")
            .put("username", username.trim())
            .put("password", password)
        val rpc = callLocalRpc(req, readTimeoutMs = 4000)
        if (rpc != null) {
            return rpcToCmdResult(rpc)
        }
        if (ShizukuBridge.queryStatus() == ShizukuStatus.READY) {
            val res = ShizukuBridge.execRdpsd(
                context,
                listOf("--set-password", "--user", username.trim()),
                stdinText = "$password\n",
            )
            if (res.ok) {
                ShizukuBridge.execRdpsd(context, listOf("--reload"))
            }
            return res
        }
        val safeUser = shellSingleQuote(username.trim())
        val res = runRootRdpsd(
            context,
            "--set-password --user $safeUser",
            stdinText = "$password\n",
        )
        if (res.ok) {
            runRootRdpsd(context, "--reload")
        }
        return res
    }

    fun saveSettings(
        context: Context,
        canvasMode: String,
        androidCursor: Boolean,
        clientCursor: Boolean,
        turnScreenOff: Boolean,
        audioEnabled: Boolean,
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
        val safePort = port.coerceIn(1, 65535)

        val req = JSONObject()
            .put("op", "set_config")
            .put("canvas_mode", canvasMode)
            .put("android_cursor", androidCursor)
            .put("client_cursor", clientCursor)
            .put("turn_screen_off", turnScreenOff)
            .put("audio_enabled", audioEnabled)
            .put("autostart", autostart)
            .put("port", safePort)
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

        if (ShizukuBridge.queryStatus() == ShizukuStatus.READY) {
            val args = listOf(
                "--set-canvas-mode", canvasMode,
                "--set-android-cursor", androidCursor.toString(),
                "--set-client-cursor", clientCursor.toString(),
                "--set-turn-screen-off", turnScreenOff.toString(),
                "--set-audio", audioEnabled.toString(),
                "--set-autostart", autostart.toString(),
                "--set-port", safePort.toString(),
                "--set-fps", safeFps.toString(),
                "--set-bitrate", safeBitrate.toString(),
                "--set-input-backend", inputBackend,
                "--set-shortcut-back", shortcutBack,
                "--set-shortcut-home", shortcutHome,
                "--set-shortcut-recents", shortcutRecents,
                "--set-rotation-shortcut", rotationShortcut,
            )
            val saveRes = ShizukuBridge.execRdpsd(context, args)
            if (saveRes.ok) {
                ShizukuBridge.execRdpsd(context, listOf("--reload"))
            }
            return saveRes
        }

        val argLine = buildString {
            append("--set-canvas-mode ").append(shellSingleQuote(canvasMode))
            append(" --set-android-cursor ").append(androidCursor)
            append(" --set-client-cursor ").append(clientCursor)
            append(" --set-turn-screen-off ").append(turnScreenOff)
            append(" --set-audio ").append(audioEnabled)
            append(" --set-autostart ").append(autostart)
            append(" --set-port ").append(safePort)
            append(" --set-fps ").append(safeFps)
            append(" --set-bitrate ").append(safeBitrate)
            append(" --set-input-backend ").append(shellSingleQuote(inputBackend))
            append(" --set-shortcut-back ").append(shellSingleQuote(shortcutBack))
            append(" --set-shortcut-home ").append(shellSingleQuote(shortcutHome))
            append(" --set-shortcut-recents ").append(shellSingleQuote(shortcutRecents))
            append(" --set-rotation-shortcut ").append(shellSingleQuote(rotationShortcut))
        }
        val saveRes = runRootRdpsd(context, argLine)
        if (!saveRes.ok) return saveRes
        runRootRdpsd(context, "--reload")
        return saveRes
    }

    fun exportProfiles(context: Context, hostIp: String): CmdResult {
        val host = hostIp.ifBlank { "127.0.0.1" }
        val req = JSONObject()
            .put("op", "export_profiles")
            .put("host", host)
        val rpc = callLocalRpc(req, readTimeoutMs = 4000)
        if (rpc != null) {
            return rpcToCmdResult(rpc)
        }
        val rdpPath = "/sdcard/Download/android-rdps.rdp"
        val cerPath = "/sdcard/Download/android-rdps.cer"
        if (ShizukuBridge.queryStatus() == ShizukuStatus.READY) {
            val r1 = ShizukuBridge.execRdpsd(context, listOf("--export-rdp", rdpPath, "--export-rdp-host", host))
            if (!r1.ok) return r1
            return ShizukuBridge.execRdpsd(context, listOf("--export-cert", cerPath))
        }
        val safeHost = shellSingleQuote(host)
        val r1 = runRootRdpsd(context, "--export-rdp $rdpPath --export-rdp-host $safeHost")
        if (!r1.ok) return r1
        return runRootRdpsd(context, "--export-cert $cerPath")
    }

    /**
     * Runs `rdpsd` under Root `su`, preferring the flashed Root module (`/data/adb/modules/rdpsd`)
     * when present and seamlessly falling back to the APK's bundled `librdpsd.so` + `rdps-helper.dex`
     * staged into `/data/local/tmp/rdpsd/` when only the standalone APK is installed.
     */
    private fun runRootRdpsd(
        context: Context,
        argsLine: String,
        stdinText: String? = null,
    ): CmdResult {
        val bundledBin = ShizukuBridge.resolveBundledRdpsdPath(context)
        val cachedDexFile = extractAssetDexToCache(context)

        val setupAndExec = buildString {
            append("if [ -x ").append(MODULE_RDPSD_BIN).append(" ]; then ")
            append(MODULE_RDPSD_BIN).append(" --config ").append(MODULE_RDPSD_CFG).append(" ").append(argsLine)
            append("; else ")
            append("mkdir -p ").append(STANDALONE_DIR).append("/tls && chmod 0700 ").append(STANDALONE_DIR).append(" ").append(STANDALONE_DIR).append("/tls; ")
            if (!bundledBin.isNullOrBlank()) {
                val safeBin = shellSingleQuote(bundledBin)
                append("if [ ! -x ").append(STANDALONE_BIN).append(" ] || [ ").append(safeBin).append(" -nt ").append(STANDALONE_BIN).append(" ]; then ")
                append("cp -f ").append(safeBin).append(" ").append(STANDALONE_BIN).append(".tmp && chmod 0755 ").append(STANDALONE_BIN).append(".tmp && mv -f ").append(STANDALONE_BIN).append(".tmp ").append(STANDALONE_BIN).append("; fi; ")
            }
            if (cachedDexFile != null) {
                val safeDex = shellSingleQuote(cachedDexFile.absolutePath)
                append("cp -f ").append(safeDex).append(" ").append(STANDALONE_DEX).append(".tmp && chmod 0644 ").append(STANDALONE_DEX).append(".tmp && mv -f ").append(STANDALONE_DEX).append(".tmp ").append(STANDALONE_DEX).append("; ")
            }
            append(STANDALONE_BIN).append(" --config ").append(STANDALONE_CFG).append(" --helper-dex ").append(STANDALONE_DEX).append(" ").append(argsLine)
            append("; fi")
        }
        return runRoot(setupAndExec, stdinText)
    }

    private fun extractAssetDexToCache(context: Context): File? {
        return try {
            val bytes = ShizukuBridge.loadBundledHelperDex(context) ?: return null
            val out = File(context.cacheDir, "rdps-helper.dex")
            if (!out.exists() || out.length().toInt() != bytes.size) {
                out.writeBytes(bytes)
            }
            out
        } catch (_: Throwable) {
            null
        }
    }

    private fun parseStatusJson(
        j: JSONObject,
        localIp: String,
        channel: String,
        shizuku: ShizukuStatus,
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
            audioEnabled = j.optBoolean("audio_enabled", true),
            fps = j.optInt("fps", 0),
            bitrateKbps = j.optInt("bitrate_kbps", 0),
            inputBackend = j.optString("input_backend", "auto"),
            shortcutBack = j.optString("shortcut_back", "Esc|Alt+Left|F1"),
            shortcutHome = j.optString("shortcut_home", "Win|Ctrl+Alt+H|Alt+Home|F2"),
            shortcutRecents = j.optString("shortcut_recents", "Menu|Ctrl+Alt+Tab|Alt+Up|F3"),
            rotationShortcut = j.optString("rotation_shortcut", "Ctrl+Alt+Shift+R|F4"),
            tlsSha256 = if (j.isNull("sha256_fingerprint")) "" else j.optString("sha256_fingerprint", ""),
            tlsSha1 = if (j.isNull("sha1_fingerprint")) "" else j.optString("sha1_fingerprint", ""),
            localIpv4 = localIp,
            controlChannel = channel,
            shizukuStatus = shizuku,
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
