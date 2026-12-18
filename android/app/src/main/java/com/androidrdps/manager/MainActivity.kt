package com.androidrdps.manager

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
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
import androidx.compose.material.icons.outlined.Tune
import androidx.compose.material.icons.rounded.Home
import androidx.compose.material.icons.rounded.Settings
import androidx.compose.material.icons.rounded.Tune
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
import com.androidrdps.manager.ui.DisplayControlScreen
import com.androidrdps.manager.ui.FloatingPillBottomBar
import com.androidrdps.manager.ui.HomeScreen
import com.androidrdps.manager.ui.NavTab
import com.androidrdps.manager.ui.RdpsExpressiveTheme
import com.androidrdps.manager.ui.SettingsScreen
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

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
    var busy by remember { mutableStateOf(false) }
    var probeOutput by remember { mutableStateOf<String?>(null) }
    var showPasswordDialog by remember { mutableStateOf(false) }
    var editDialog by remember { mutableStateOf<EditDialogState?>(null) }

    val tabs = remember {
        listOf(
            NavTab("概览", Icons.Outlined.Home, Icons.Rounded.Home),
            NavTab("画面", Icons.Outlined.Tune, Icons.Rounded.Tune),
            NavTab("设置", Icons.Outlined.Settings, Icons.Rounded.Settings),
        )
    }

    fun refresh() {
        scope.launch {
            busy = true
            status = withContext(Dispatchers.IO) { RdpsRootBridge.fetchStatus() }
            busy = false
        }
    }

    fun applyConfigUpdate(transform: RdpsStatusSnapshot.() -> RdpsStatusSnapshot) {
        val next = status.transform()
        status = next
        scope.launch {
            busy = true
            val res = withContext(Dispatchers.IO) {
                RdpsRootBridge.saveSettings(
                    canvasMode = next.canvasMode,
                    androidCursor = next.androidCursor,
                    clientCursor = next.clientCursor,
                    turnScreenOff = next.turnScreenOff,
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
            status = withContext(Dispatchers.IO) { RdpsRootBridge.fetchStatus() }
            busy = false
            snackbar.showSnackbar(
                if (res.ok) "配置已保存并热重载" else res.stderr.ifBlank { res.stdout.ifBlank { "保存失败" } }
            )
        }
    }

    fun copyToClipboard(label: String, text: String) {
        val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
        cm?.setPrimaryClip(ClipData.newPlainText(label, text))
        scope.launch { snackbar.showSnackbar("已复制 $label") }
    }

    fun runAction(successMsg: String, block: () -> CmdResult) {
        scope.launch {
            busy = true
            val res = withContext(Dispatchers.IO) { block() }
            status = withContext(Dispatchers.IO) { RdpsRootBridge.fetchStatus() }
            busy = false
            snackbar.showSnackbar(
                if (res.ok) successMsg else res.stderr.ifBlank { res.stdout.ifBlank { "操作失败" } }
            )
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
                        busy = busy,
                        bottomPadding = bottomClearance,
                        onRefresh = { refresh() },
                        onStart = { runAction("服务已启动") { RdpsRootBridge.startDaemon() } },
                        onReload = { runAction("已热重载配置 (SIGHUP)") { RdpsRootBridge.reloadDaemon() } },
                        onStop = { runAction("服务已停止") { RdpsRootBridge.stopDaemon() } },
                        onProbe = {
                            scope.launch {
                                busy = true
                                val r = withContext(Dispatchers.IO) { RdpsRootBridge.runProbe() }
                                busy = false
                                probeOutput = (r.stdout + "\n" + r.stderr).trim()
                            }
                        },
                        onExport = {
                            runAction("已导出至 Download/android-rdps.rdp & .cer") {
                                RdpsRootBridge.exportProfiles(status.localIpv4)
                            }
                        },
                        onCopyText = ::copyToClipboard,
                        onNavigateToDisplay = { selectedTab = 1 },
                        onNavigateToSettings = { selectedTab = 2 },
                    )

                    1 -> DisplayControlScreen(
                        status = status,
                        busy = busy,
                        bottomPadding = bottomClearance,
                        onUpdateConfig = ::applyConfigUpdate,
                        onEditField = { title, current, hint, numeric, onConfirm ->
                            editDialog = EditDialogState(title, current, hint, numeric, onConfirm)
                        },
                    )

                    else -> SettingsScreen(
                        status = status,
                        busy = busy,
                        bottomPadding = bottomClearance,
                        onOpenPasswordDialog = { showPasswordDialog = true },
                        onExport = {
                            runAction("已导出至 Download/android-rdps.rdp & .cer") {
                                RdpsRootBridge.exportProfiles(status.localIpv4)
                            }
                        },
                        onToggleAutostart = { checked ->
                            applyConfigUpdate { copy(autostart = checked) }
                        },
                        onStart = { runAction("服务已启动") { RdpsRootBridge.startDaemon() } },
                        onReload = { runAction("已热重载配置 (SIGHUP)") { RdpsRootBridge.reloadDaemon() } },
                        onStop = { runAction("服务已停止") { RdpsRootBridge.stopDaemon() } },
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
                    enabled = userInput.isNotBlank() && passInput.length >= 8 && !busy,
                    onClick = {
                        showPasswordDialog = false
                        runAction("凭据已更新并热重载") {
                            RdpsRootBridge.setPassword(userInput, passInput)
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
