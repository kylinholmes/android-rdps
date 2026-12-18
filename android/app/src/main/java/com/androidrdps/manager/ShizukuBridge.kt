package com.androidrdps.manager

import android.content.ComponentName
import android.content.Context
import android.content.ServiceConnection
import android.content.pm.PackageManager
import android.os.IBinder
import org.json.JSONObject
import rikka.shizuku.Shizuku
import java.io.File
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

enum class ShizukuStatus {
    NOT_AVAILABLE,
    NEED_PERMISSION,
    READY,
}

/**
 * Manages Shizuku binder availability, 1-tap permission requests, and binding to
 * [RdpsShizukuUserService] so non-root phones can deploy & run `rdpsd` completely standalone.
 */
object ShizukuBridge {
    const val PERMISSION_REQUEST_CODE = 1001

    private val bindLock = Any()

    @Volatile
    private var cachedService: IRdpsShizukuService? = null

    @Volatile
    private var cachedHelperDex: ByteArray? = null

    fun queryStatus(): ShizukuStatus {
        return try {
            if (!Shizuku.pingBinder()) {
                ShizukuStatus.NOT_AVAILABLE
            } else if (Shizuku.isPreV11()) {
                ShizukuStatus.NOT_AVAILABLE
            } else if (Shizuku.checkSelfPermission() == PackageManager.PERMISSION_GRANTED) {
                ShizukuStatus.READY
            } else {
                ShizukuStatus.NEED_PERMISSION
            }
        } catch (_: Throwable) {
            ShizukuStatus.NOT_AVAILABLE
        }
    }

    fun requestPermission(): Boolean {
        return try {
            if (!Shizuku.pingBinder() || Shizuku.isPreV11()) {
                false
            } else {
                Shizuku.requestPermission(PERMISSION_REQUEST_CODE)
                true
            }
        } catch (_: Throwable) {
            false
        }
    }

    fun execRdpsd(
        context: Context,
        args: List<String>,
        stdinText: String? = null,
    ): CmdResult {
        if (queryStatus() != ShizukuStatus.READY) {
            return CmdResult(false, "", "Shizuku 未运行或尚未授权")
        }
        val service = getOrBindService(context)
            ?: return CmdResult(false, "", "绑定 Shizuku UserService 失败，请确认 Shizuku 正在运行")

        val rdpsdSrcPath = resolveBundledRdpsdPath(context)
        val helperDexBytes = loadBundledHelperDex(context)

        return try {
            val raw = service.execRdpsd(
                rdpsdSrcPath,
                helperDexBytes,
                args.toTypedArray(),
                stdinText,
            )
            val obj = JSONObject(raw)
            val code = obj.optInt("exitCode", 1)
            CmdResult(
                ok = code == 0,
                stdout = obj.optString("stdout", ""),
                stderr = obj.optString("stderr", ""),
            )
        } catch (t: Throwable) {
            synchronized(bindLock) {
                cachedService = null
            }
            CmdResult(false, "", "Shizuku 调用异常: ${t.message}")
        }
    }

    fun resolveBundledRdpsdPath(context: Context): String? {
        val nativeDir = context.applicationInfo.nativeLibraryDir ?: return null
        val f = File(nativeDir, "librdpsd.so")
        return if (f.exists()) f.absolutePath else null
    }

    fun loadBundledHelperDex(context: Context): ByteArray? {
        cachedHelperDex?.let { return it }
        return try {
            val bytes = context.assets.open("rdps-helper.dex").use { it.readBytes() }
            cachedHelperDex = bytes
            bytes
        } catch (_: Throwable) {
            null
        }
    }

    private fun getOrBindService(context: Context): IRdpsShizukuService? {
        synchronized(bindLock) {
            val existing = cachedService
            if (existing != null && existing.asBinder().isBinderAlive) {
                return existing
            }
            cachedService = null

            val latch = CountDownLatch(1)
            var bound: IRdpsShizukuService? = null

            val args = Shizuku.UserServiceArgs(
                ComponentName(context.packageName, RdpsShizukuUserService::class.java.name)
            )
                .daemon(false)
                .processNameSuffix("shizuku_runner")
                .debuggable(BuildConfig.DEBUG)
                .version(BuildConfig.VERSION_CODE)

            val conn = object : ServiceConnection {
                override fun onServiceConnected(name: ComponentName?, service: IBinder?) {
                    if (service != null && service.pingBinder()) {
                        bound = IRdpsShizukuService.Stub.asInterface(service)
                        cachedService = bound
                    }
                    latch.countDown()
                }

                override fun onServiceDisconnected(name: ComponentName?) {
                    synchronized(bindLock) {
                        cachedService = null
                    }
                }
            }

            try {
                Shizuku.bindUserService(args, conn)
            } catch (_: Throwable) {
                return null
            }

            latch.await(6, TimeUnit.SECONDS)
            return bound
        }
    }
}
