package com.androidrdps.manager

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.pm.PackageManager
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.animation.Crossfade
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Home
import androidx.compose.material.icons.outlined.Settings
import androidx.compose.material.icons.rounded.Home
import androidx.compose.material.icons.rounded.Settings
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import com.androidrdps.manager.ui.FloatingPillBottomBar
import com.androidrdps.manager.ui.HomeScreen
import com.androidrdps.manager.ui.NavTab
import com.androidrdps.manager.ui.RdpsExpressiveTheme
import com.androidrdps.manager.ui.SettingsScreen
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import rikka.shizuku.Shizuku

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        setContent {
            RdpsExpressiveTheme {
                RdpsAppShell()
            }
        }
    }
}

private data class EditDialogState(
    val title: String,
    val initialValue: String,
    val hint: String,
    val numeric: Boolean,
    val onConfirm: (String) -> Unit,
)

@Composable
private fun RdpsAppShell() {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val snackbar = remember { SnackbarHostState() }

    var selectedTab by remember { mutableIntStateOf(0) }
    var status by remember { mutableStateOf(RdpsStatusSnapshot()) }
    var isRefreshing by remember { mutableStateOf(false) }
    var serviceBusy by remember { mutableStateOf(false) }
    var probeOutput by remember { mutableStateOf<String?>(null) }
    var showPasswordDialog by remember { mutableStateOf(false) }
    var editDialog by remember { mutableStateOf<EditDialogState?>(null) }
    val pendingConfigChannel = remember { Channel<RdpsStatusSnapshot>(Channel.CONFLATED) }

    val tabs = remember {
        listOf(
            NavTab("概览", Icons.Outlined.Home, Icons.Rounded.Home),
            NavTab("设置", Icons.Outlined.Settings, Icons.Rounded.Settings),
        )
    }

    fun showNotice(msg: String) {
        scope.launch {
            snackbar.currentSnackbarData?.dismiss()
            snackbar.showSnackbar(msg)
        }
    }

    fun refresh(showPullIndicator: Boolean = false) {
        scope.launch {
            if (showPullIndicator) isRefreshing = true
            status = withContext(Dispatchers.IO) { RdpsRootBridge.fetchStatus(context) }
            if (showPullIndicator) isRefreshing = false
        }
    }

    // Coalesced background config writer: switches & enum tiles respond in 0ms without blocking
    // UI input or triggering pull-to-refresh spinners; rapid multi-taps coalesce cleanly.
    LaunchedEffect(Unit) {
        for (next in pendingConfigChannel) {
            val res = withContext(Dispatchers.IO) {
                RdpsRootBridge.saveSettings(
                    context = context,
                    canvasMode = next.canvasMode,
                    androidCursor = next.androidCursor,
                    clientCursor = next.clientCursor,
                    turnScreenOff = next.turnScreenOff,
                    audioEnabled = next.audioEnabled,
                    autostart = next.autostart,
                    port = next.port,
                    fps = next.fps,
                    bitrateKbps = next.bitrateKbps,
                    inputBackend = next.inputBackend,
                    shortcutBack = next.shortcutBack,
                    shortcutHome = next.shortcutHome,
                    shortcutRecents = next.shortcutRecents,
                    rotationShortcut = next.rotationShortcut,
                )
            }
            if (!res.ok) {
                status = withContext(Dispatchers.IO) { RdpsRootBridge.fetchStatus(context) }
                showNotice(res.stderr.ifBlank { res.stdout.ifBlank { "保存失败" } })
            }
        }
    }

    fun applyConfigUpdate(transform: RdpsStatusSnapshot.() -> RdpsStatusSnapshot) {
        val next = status.transform()
        status = next
        pendingConfigChannel.trySend(next)
    }

    fun copyToClipboard(label: String, text: String) {
        val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
        cm?.setPrimaryClip(ClipData.newPlainText(label, text))
        showNotice("已复制 $label")
    }

    fun runAction(successMsg: String, block: () -> CmdResult) {
        scope.launch {
            serviceBusy = true
            val res = withContext(Dispatchers.IO) { block() }
            status = withContext(Dispatchers.IO) { RdpsRootBridge.fetchStatus(context) }
            serviceBusy = false
            showNotice(
                if (res.ok) successMsg else res.stderr.ifBlank { res.stdout.ifBlank { "操作失败" } }
            )
        }
    }

    DisposableEffect(Unit) {
        val permListener = Shizuku.OnRequestPermissionResultListener { requestCode, grantResult ->
            if (requestCode == ShizukuBridge.PERMISSION_REQUEST_CODE) {
                if (grantResult == PackageManager.PERMISSION_GRANTED) {
                    scope.launch { snackbar.showSnackbar("Shizuku 授权成功，可直接启动服务") }
                } else {
                    scope.launch { snackbar.showSnackbar("未授予 Shizuku 权限") }
                }
                refresh()
            }
        }
        val binderReceived = Shizuku.OnBinderReceivedListener { refresh() }
        val binderDead = Shizuku.OnBinderDeadListener { refresh() }
        try {
            Shizuku.addRequestPermissionResultListener(permListener)
            Shizuku.addBinderReceivedListenerSticky(binderReceived)
            Shizuku.addBinderDeadListener(binderDead)
        } catch (_: Throwable) {
        }
        onDispose {
            try {
                Shizuku.removeRequestPermissionResultListener(permListener)
                Shizuku.removeBinderReceivedListener(binderReceived)
                Shizuku.removeBinderDeadListener(binderDead)
            } catch (_: Throwable) {
            }
        }
    }

    LaunchedEffect(Unit) { refresh() }

    Scaffold(
        containerColor = MaterialTheme.colorScheme.surfaceContainer,
        snackbarHost = {
            SnackbarHost(
                hostState = snackbar,
                modifier = Modifier.padding(bottom = 84.dp),
            )
        },
    ) { _ ->
        Box(modifier = Modifier.fillMaxSize()) {
            val navBarBottom = WindowInsets.navigationBars.asPaddingValues().calculateBottomPadding()
            val bottomClearance = 96.dp + navBarBottom
            Crossfade(targetState = selectedTab, label = "TabCrossfade") { tab ->
                when (tab) {
                    0 -> HomeScreen(
                        status = status,
                        isRefreshing = isRefreshing,
                        busy = serviceBusy,
                        bottomPadding = bottomClearance,
                        onRefresh = { refresh(showPullIndicator = true) },
                        onStart = { runAction("服务已启动") { RdpsRootBridge.startDaemon(context) } },
                        onRequestShizuku = {
                            if (!ShizukuBridge.requestPermission()) {
                                showNotice("请先启动 Shizuku 服务")
                            }
                        },
                        onReload = { runAction("已热重载配置 (SIGHUP)") { RdpsRootBridge.reloadDaemon(context) } },
                        onStop = { runAction("服务已停止") { RdpsRootBridge.stopDaemon(context) } },
                        onCopyText = ::copyToClipboard,
                        onUpdateConfig = ::applyConfigUpdate,
                        onOpenPasswordDialog = { showPasswordDialog = true },
                    )

                    else -> SettingsScreen(
                        status = status,
                        busy = serviceBusy,
                        bottomPadding = bottomClearance,
                        onOpenPasswordDialog = { showPasswordDialog = true },
                        onExport = {
                            runAction("已导出至 Download/android-rdps.rdp & .cer") {
                                RdpsRootBridge.exportProfiles(context, status.localIpv4)
                            }
                        },
                        onUpdateConfig = ::applyConfigUpdate,
                        onEditCustomPort = { current, onConfirm ->
                            editDialog = EditDialogState("自定义监听端口", current, "范围 1 – 65535，默认 3389", true, onConfirm)
                        },
                        onStart = { runAction("服务已启动") { RdpsRootBridge.startDaemon(context) } },
                        onReload = { runAction("已热重载配置 (SIGHUP)") { RdpsRootBridge.reloadDaemon(context) } },
                        onStop = { runAction("服务已停止") { RdpsRootBridge.stopDaemon(context) } },
                        onProbe = {
                            scope.launch {
                                serviceBusy = true
                                val r = withContext(Dispatchers.IO) { RdpsRootBridge.runProbe(context) }
                                serviceBusy = false
                                probeOutput = (r.stdout + "\n" + r.stderr).trim()
                            }
                        },
                        onCopyText = ::copyToClipboard,
                    )
                }
            }

            FloatingPillBottomBar(
                tabs = tabs,
                selectedIndex = selectedTab,
                onSelect = { selectedTab = it },
                modifier = Modifier.align(Alignment.BottomCenter),
            )
        }
    }

    if (showPasswordDialog) {
        var userInput by remember { mutableStateOf(status.username.ifBlank { "android" }) }
        var passInput by remember { mutableStateOf("") }
        AlertDialog(
            onDismissRequest = { showPasswordDialog = false },
            title = { Text("设置 NLA 登录凭据") },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    OutlinedTextField(
                        value = userInput,
                        onValueChange = { userInput = it },
                        label = { Text("用户名") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    OutlinedTextField(
                        value = passInput,
                        onValueChange = { passInput = it },
                        label = { Text("新密码（至少 8 位）") },
                        singleLine = true,
                        visualTransformation = PasswordVisualTransformation(),
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            },
            confirmButton = {
                Button(
                    enabled = userInput.isNotBlank() && passInput.length >= 8 && !serviceBusy,
                    onClick = {
                        showPasswordDialog = false
                        runAction("凭据已更新并热重载") {
                            RdpsRootBridge.setPassword(context, userInput, passInput)
                        }
                    },
                ) { Text("保存") }
            },
            dismissButton = {
                TextButton(onClick = { showPasswordDialog = false }) { Text("取消") }
            },
        )
    }

    editDialog?.let { dlg ->
        var text by remember(dlg) { mutableStateOf(dlg.initialValue) }
        AlertDialog(
            onDismissRequest = { editDialog = null },
            title = { Text(dlg.title) },
            text = {
                OutlinedTextField(
                    value = text,
                    onValueChange = { text = it },
                    supportingText = { Text(dlg.hint) },
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(
                        keyboardType = if (dlg.numeric) KeyboardType.Number else KeyboardType.Text,
                    ),
                    modifier = Modifier.fillMaxWidth(),
                )
            },
            confirmButton = {
                Button(
                    enabled = text.isNotBlank(),
                    onClick = {
                        val v = text
                        editDialog = null
                        dlg.onConfirm(v)
                    },
                ) { Text("确定") }
            },
            dismissButton = {
                TextButton(onClick = { editDialog = null }) { Text("取消") }
            },
        )
    }

    if (probeOutput != null) {
        AlertDialog(
            onDismissRequest = { probeOutput = null },
            confirmButton = {
                TextButton(onClick = { probeOutput = null }) { Text("关闭") }
            },
            title = { Text("ROM 兼容性自检报告") },
            text = {
                Text(
                    text = probeOutput!!,
                    style = MaterialTheme.typography.bodySmall,
                    fontFamily = FontFamily.Monospace,
                    modifier = Modifier.verticalScroll(rememberScrollState()),
                )
            },
        )
    }
}
