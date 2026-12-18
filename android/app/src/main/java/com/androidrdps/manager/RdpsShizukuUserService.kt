package com.androidrdps.manager

import android.system.Os
import org.json.JSONObject
import java.io.BufferedReader
import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream
import java.io.InputStreamReader
import java.util.Arrays
import java.util.concurrent.TimeUnit
import kotlin.system.exitProcess

/**
 * Shizuku UserService running directly inside Shizuku's privileged process (`uid=2000 shell`,
 * `u:r:shell:s0`, or `uid=0 root` if Shizuku runs in root mode).
 *
 * Stages the bundled `librdpsd.so` and `rdps-helper.dex` from `rdps-manager.apk` into
 * `/data/local/tmp/rdpsd/` and executes `rdpsd` commands with zero external PC scripts.
 */
class RdpsShizukuUserService : IRdpsShizukuService.Stub() {
    companion object {
        private const val BASE_DIR = "/data/local/tmp/rdpsd"
        private const val TLS_DIR = "$BASE_DIR/tls"
        private const val RDPSD_BIN = "$BASE_DIR/rdpsd"
        private const val HELPER_DEX = "$BASE_DIR/rdps-helper.dex"
        private const val CONFIG_PATH = "$BASE_DIR/rdpsd.toml"
        private const val BIN_STAMP = "$BASE_DIR/.rdpsd.stamp"
    }

    override fun destroy() {
        exitProcess(0)
    }

    override fun execRdpsd(
        rdpsdSrcPath: String?,
        helperDexBytes: ByteArray?,
        args: Array<out String>?,
        stdinText: String?,
    ): String {
        return try {
            val baseDir = File(BASE_DIR)
            val tlsDir = File(TLS_DIR)
            if (!baseDir.exists()) baseDir.mkdirs()
            if (!tlsDir.exists()) tlsDir.mkdirs()
            tryChmod(baseDir.absolutePath, 0b111_000_000) // 0700
            tryChmod(tlsDir.absolutePath, 0b111_000_000) // 0700

            syncRdpsdBinary(rdpsdSrcPath)
            syncHelperDex(helperDexBytes)

            val rdpsdFile = File(RDPSD_BIN)
            if (!rdpsdFile.exists()) {
                return encodeResult(1, "", "未找到内置 rdpsd 二进制文件 ($rdpsdSrcPath)")
            }

            val argv = mutableListOf(
                RDPSD_BIN,
                "--config",
                CONFIG_PATH,
                "--helper-dex",
                HELPER_DEX,
            )
            if (args != null) {
                argv.addAll(args)
            }

            val proc = ProcessBuilder(argv).start()
            if (stdinText != null) {
                proc.outputStream.bufferedWriter(Charsets.UTF_8).use { w ->
                    w.write(stdinText)
                    w.flush()
                }
            } else {
                proc.outputStream.close()
            }

            val stdoutBuf = StringBuilder()
            val stderrBuf = StringBuilder()
            val tOut = Thread {
                try {
                    BufferedReader(InputStreamReader(proc.inputStream, Charsets.UTF_8)).use { r ->
                        stdoutBuf.append(r.readText())
                    }
                } catch (_: Throwable) {
                }
            }
            val tErr = Thread {
                try {
                    BufferedReader(InputStreamReader(proc.errorStream, Charsets.UTF_8)).use { r ->
                        stderrBuf.append(r.readText())
                    }
                } catch (_: Throwable) {
                }
            }
            tOut.start()
            tErr.start()

            val finished = proc.waitFor(25, TimeUnit.SECONDS)
            if (!finished) {
                proc.destroyForcibly()
                return encodeResult(124, stdoutBuf.toString().trim(), "rdpsd 执行超时 (25s)")
            }
            tOut.join(2000)
            tErr.join(2000)

            encodeResult(proc.exitValue(), stdoutBuf.toString().trim(), stderrBuf.toString().trim())
        } catch (t: Throwable) {
            encodeResult(1, "", "${t.javaClass.simpleName}: ${t.message}")
        }
    }

    private fun syncRdpsdBinary(srcPath: String?) {
        if (srcPath.isNullOrBlank()) return
        val src = File(srcPath)
        if (!src.exists() || !src.canRead()) return

        val dst = File(RDPSD_BIN)
        val stampFile = File(BIN_STAMP)
        val expectedStamp = "${src.length()}:${src.lastModified()}"
        val currentStamp = if (stampFile.exists()) {
            try {
                stampFile.readText().trim()
            } catch (_: Throwable) {
                ""
            }
        } else {
            ""
        }
        if (dst.exists() && dst.length() == src.length() && currentStamp == expectedStamp) {
            tryChmod(dst.absolutePath, 0b111_101_101) // 0755
            return
        }

        val tmp = File("$RDPSD_BIN.tmp")
        FileInputStream(src).use { input ->
            FileOutputStream(tmp).use { output ->
                val buf = ByteArray(64 * 1024)
                while (true) {
                    val n = input.read(buf)
                    if (n <= 0) break
                    output.write(buf, 0, n)
                }
                output.fd.sync()
            }
        }
        tryChmod(tmp.absolutePath, 0b111_101_101) // 0755
        if (!tmp.renameTo(dst)) {
            dst.delete()
            tmp.renameTo(dst)
        }
        tryChmod(dst.absolutePath, 0b111_101_101) // 0755
        try {
            stampFile.writeText(expectedStamp)
        } catch (_: Throwable) {
        }
    }

    private fun syncHelperDex(dexBytes: ByteArray?) {
        if (dexBytes == null || dexBytes.isEmpty()) return
        val dst = File(HELPER_DEX)
        if (dst.exists() && dst.length().toInt() == dexBytes.size) {
            try {
                if (Arrays.equals(dst.readBytes(), dexBytes)) {
                    tryChmod(dst.absolutePath, 0b110_100_100) // 0644
                    return
                }
            } catch (_: Throwable) {
            }
        }
        val tmp = File("$HELPER_DEX.tmp")
        FileOutputStream(tmp).use { out ->
            out.write(dexBytes)
            out.fd.sync()
        }
        tryChmod(tmp.absolutePath, 0b110_100_100) // 0644
        if (!tmp.renameTo(dst)) {
            dst.delete()
            tmp.renameTo(dst)
        }
        tryChmod(dst.absolutePath, 0b110_100_100) // 0644
    }

    private fun tryChmod(path: String, mode: Int) {
        try {
            Os.chmod(path, mode)
        } catch (_: Throwable) {
        }
    }

    private fun encodeResult(exitCode: Int, stdout: String, stderr: String): String {
        return JSONObject()
            .put("exitCode", exitCode)
            .put("stdout", stdout)
            .put("stderr", stderr)
            .toString()
    }
}
