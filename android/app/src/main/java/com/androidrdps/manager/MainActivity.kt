package com.androidrdps.manager

import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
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
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        setContent {
            RdpsManagerTheme {
                RdpsManagerScreen()
            }
        }
    }
}

@Composable
private fun RdpsManagerTheme(content: @Composable () -> Unit) {
    val dark = isSystemInDarkTheme()
    val ctx = LocalContext.current
    val colors = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
        if (dark) dynamicDarkColorScheme(ctx) else dynamicLightColorScheme(ctx)
    } else {
        if (dark) darkColorScheme() else lightColorScheme()
    }
    MaterialTheme(colorScheme = colors, content = content)
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun RdpsManagerScreen() {
    val scope = rememberCoroutineScope()
    val snackbar = remember { SnackbarHostState() }

    var status by remember { mutableStateOf(RdpsStatusSnapshot()) }
    var busy by remember { mutableStateOf(false) }
    var probeOutput by remember { mutableStateOf<String?>(null) }

    var username by remember { mutableStateOf("android") }
    var password by remember { mutableStateOf("") }
    var canvasMode by remember { mutableStateOf("device") }
    var androidCursor by remember { mutableStateOf(true) }
    var clientCursor by remember { mutableStateOf(true) }
    var turnScreenOff by remember { mutableStateOf(false) }
    var autostart by remember { mutableStateOf(true) }
    var portText by remember { mutableStateOf("3389") }
    var fpsText by remember { mutableStateOf("30") }
    var bitrateText by remember { mutableStateOf("16000") }
    var inputBackend by remember { mutableStateOf("auto") }
    var shortcutBack by remember { mutableStateOf("Esc|Alt+Left|F1") }
    var shortcutHome by remember { mutableStateOf("Win|Ctrl+Alt+H|Alt+Home|F2") }
    var shortcutRecents by remember { mutableStateOf("Menu|Ctrl+Alt+Tab|Alt+Up|F3") }
    var rotationShortcut by remember { mutableStateOf("Ctrl+Alt+Shift+R|F4") }

    fun applySnapshot(snap: RdpsStatusSnapshot) {
        status = snap
        username = snap.username
        canvasMode = snap.canvasMode
        androidCursor = snap.androidCursor
        clientCursor = snap.clientCursor
        turnScreenOff = snap.turnScreenOff
        autostart = snap.autostart
        portText = snap.port.toString()
        fpsText = snap.fps.toString()
        bitrateText = snap.bitrateKbps.toString()
        inputBackend = snap.inputBackend
        shortcutBack = snap.shortcutBack
        shortcutHome = snap.shortcutHome
        shortcutRecents = snap.shortcutRecents
        rotationShortcut = snap.rotationShortcut
    }

    fun refresh() {
        scope.launch {
            busy = true
            val snap = withContext(Dispatchers.IO) { RdpsRootBridge.fetchStatus() }
            applySnapshot(snap)
            busy = false
        }
    }

    LaunchedEffect(Unit) { refresh() }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("Android RDPS Manager") },
                actions = {
                    TextButton(enabled = !busy, onClick = { refresh() }) {
                        Text("刷新")
                    }
                }
            )
        },
        snackbarHost = { SnackbarHost(snackbar) },
    ) { padding ->
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(padding)
                .padding(horizontal = 16.dp)
                .verticalScroll(rememberScrollState()),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            // 1. Service Status Card
            Card(modifier = Modifier.fillMaxWidth()) {
                Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text("服务状态", style = MaterialTheme.typography.titleMedium)
                    Text(
                        if (status.running) "运行中 (PID ${status.pid ?: "-"}) · ${status.localIpv4}:${status.port}"
                        else "未运行 · ${status.localIpv4}:${status.port}",
                        style = MaterialTheme.typography.bodyMedium,
                    )
                    if (status.controlChannel.isNotBlank()) {
                        Text(
                            "控制通道: ${status.controlChannel}",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.primary,
                        )
                    }
                    if (status.tlsSha256.isNotBlank()) {
                        Text(
                            "TLS SHA-256: ${status.tlsSha256}",
                            style = MaterialTheme.typography.bodySmall,
                            fontFamily = FontFamily.Monospace,
                        )
                    }
                    if (!status.rawError.isNullOrBlank()) {
                        Text(status.rawError!!, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall)
                    }
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Button(
                            enabled = !busy,
                            onClick = {
                                scope.launch {
                                    busy = true
                                    val r = withContext(Dispatchers.IO) { RdpsRootBridge.startDaemon() }
                                    applySnapshot(withContext(Dispatchers.IO) { RdpsRootBridge.fetchStatus() })
                                    busy = false
                                    snackbar.showSnackbar(if (r.ok) "rdpsd 已启动" else r.stderr.ifBlank { r.stdout })
                                }
                            }
                        ) { Text("启动") }
                        OutlinedButton(
                            enabled = !busy,
                            onClick = {
                                scope.launch {
                                    busy = true
                                    val r = withContext(Dispatchers.IO) { RdpsRootBridge.reloadDaemon() }
                                    applySnapshot(withContext(Dispatchers.IO) { RdpsRootBridge.fetchStatus() })
                                    busy = false
                                    snackbar.showSnackbar(if (r.ok) "已热重载 (SIGHUP)" else r.stderr.ifBlank { r.stdout })
                                }
                            }
                        ) { Text("重载") }
                        OutlinedButton(
                            enabled = !busy,
                            onClick = {
                                scope.launch {
                                    busy = true
                                    val r = withContext(Dispatchers.IO) { RdpsRootBridge.stopDaemon() }
                                    applySnapshot(withContext(Dispatchers.IO) { RdpsRootBridge.fetchStatus() })
                                    busy = false
                                    snackbar.showSnackbar(if (r.ok) "rdpsd 已停止" else r.stderr.ifBlank { r.stdout })
                                }
                            }
                        ) { Text("停止") }
                        OutlinedButton(
                            enabled = !busy,
                            onClick = {
                                scope.launch {
                                    busy = true
                                    val r = withContext(Dispatchers.IO) { RdpsRootBridge.runProbe() }
                                    busy = false
                                    probeOutput = (r.stdout + "\n" + r.stderr).trim()
                                }
                            }
                        ) { Text("自检") }
                    }
                }
            }

            // 2. Credentials & Profile Export Card
            Card(modifier = Modifier.fillMaxWidth()) {
                Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        if (status.credentialsConfigured) "NLA 凭据（已配置）" else "NLA 凭据（未配置，需先设置）",
                        style = MaterialTheme.typography.titleMedium,
                    )
                    OutlinedTextField(
                        value = username,
                        onValueChange = { username = it },
                        label = { Text("用户名") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    OutlinedTextField(
                        value = password,
                        onValueChange = { password = it },
                        label = { Text("密码 (至少 8 位，走 stdin 管道)") },
                        singleLine = true,
                        visualTransformation = PasswordVisualTransformation(),
                        modifier = Modifier.fillMaxWidth(),
                    )
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Button(
                            enabled = !busy && password.length >= 8 && username.isNotBlank(),
                            onClick = {
                                scope.launch {
                                    busy = true
                                    val r = withContext(Dispatchers.IO) { RdpsRootBridge.setPassword(username, password) }
                                    if (r.ok) {
                                        withContext(Dispatchers.IO) { RdpsRootBridge.reloadDaemon() }
                                        password = ""
                                    }
                                    applySnapshot(withContext(Dispatchers.IO) { RdpsRootBridge.fetchStatus() })
                                    busy = false
                                    snackbar.showSnackbar(if (r.ok) "凭据已更新并热重载" else r.stderr.ifBlank { r.stdout })
                                }
                            }
                        ) { Text("保存密码") }
                        OutlinedButton(
                            enabled = !busy,
                            onClick = {
                                scope.launch {
                                    busy = true
                                    val r = withContext(Dispatchers.IO) { RdpsRootBridge.exportProfiles(status.localIpv4) }
                                    busy = false
                                    snackbar.showSnackbar(
                                        if (r.ok) "已导出到 Download/android-rdps.rdp & .cer"
                                        else r.stderr.ifBlank { r.stdout }
                                    )
                                }
                            }
                        ) { Text("导出 .rdp / .cer") }
                    }
                }
            }

            // 3. Display, Cursor & Power Card
            Card(modifier = Modifier.fillMaxWidth()) {
                Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Text("画面、光标与电源", style = MaterialTheme.typography.titleMedium)

                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        FilterChip(
                            selected = canvasMode == "device",
                            onClick = { canvasMode = "device" },
                            label = { Text("Device 紧凑窗口") }
                        )
                        FilterChip(
                            selected = canvasMode == "client",
                            onClick = { canvasMode = "client" },
                            label = { Text("Client 自适应窗口") }
                        )
                    }

                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        FilterChip(
                            selected = inputBackend == "auto",
                            onClick = { inputBackend = "auto" },
                            label = { Text("输入: Auto") }
                        )
                        FilterChip(
                            selected = inputBackend == "input_manager",
                            onClick = { inputBackend = "input_manager" },
                            label = { Text("InputManager") }
                        )
                        FilterChip(
                            selected = inputBackend == "uinput",
                            onClick = { inputBackend = "uinput" },
                            label = { Text("uinput") }
                        )
                    }

                    SwitchRow("开机自启动 (autostart)", autostart) { autostart = it }
                    SwitchRow("安卓流内光标 (android_cursor)", androidCursor) { androidCursor = it }
                    SwitchRow("Windows 本地光标 (client_cursor)", clientCursor) { clientCursor = it }
                    SwitchRow("会话期间关闭物理屏幕 (turn_screen_off)", turnScreenOff) { turnScreenOff = it }

                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        OutlinedTextField(
                            value = portText,
                            onValueChange = { portText = it },
                            label = { Text("端口") },
                            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                            singleLine = true,
                            modifier = Modifier.weight(1f),
                        )
                        OutlinedTextField(
                            value = fpsText,
                            onValueChange = { fpsText = it },
                            label = { Text("FPS") },
                            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                            singleLine = true,
                            modifier = Modifier.weight(1f),
                        )
                        OutlinedTextField(
                            value = bitrateText,
                            onValueChange = { bitrateText = it },
                            label = { Text("码率 kbps") },
                            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                            singleLine = true,
                            modifier = Modifier.weight(1.3f),
                        )
                    }
                }
            }

            // 4. Shortcuts Card
            Card(modifier = Modifier.fillMaxWidth()) {
                Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text("三大金刚与旋转快捷键", style = MaterialTheme.typography.titleMedium)
                    OutlinedTextField(
                        value = shortcutBack,
                        onValueChange = { shortcutBack = it },
                        label = { Text("返回 (Back)") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    OutlinedTextField(
                        value = shortcutHome,
                        onValueChange = { shortcutHome = it },
                        label = { Text("主页 (Home)") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    OutlinedTextField(
                        value = shortcutRecents,
                        onValueChange = { shortcutRecents = it },
                        label = { Text("多任务 (Recents)") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                    OutlinedTextField(
                        value = rotationShortcut,
                        onValueChange = { rotationShortcut = it },
                        label = { Text("横竖屏切换") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            }

            Button(
                enabled = !busy,
                modifier = Modifier.fillMaxWidth(),
                onClick = {
                    scope.launch {
                        busy = true
                        val r = withContext(Dispatchers.IO) {
                            RdpsRootBridge.saveSettings(
                                canvasMode = canvasMode,
                                androidCursor = androidCursor,
                                clientCursor = clientCursor,
                                turnScreenOff = turnScreenOff,
                                autostart = autostart,
                                port = portText.toIntOrNull() ?: 3389,
                                fps = fpsText.toIntOrNull() ?: 30,
                                bitrateKbps = bitrateText.toIntOrNull() ?: 16000,
                                inputBackend = inputBackend,
                                shortcutBack = shortcutBack,
                                shortcutHome = shortcutHome,
                                shortcutRecents = shortcutRecents,
                                rotationShortcut = rotationShortcut,
                            )
                        }
                        applySnapshot(withContext(Dispatchers.IO) { RdpsRootBridge.fetchStatus() })
                        busy = false
                        snackbar.showSnackbar(
                            if (r.ok) "配置已保存并热重载（端口变更需重启服务）"
                            else r.stderr.ifBlank { r.stdout }
                        )
                    }
                }
            ) {
                Text("保存配置并热重载")
            }

            Spacer(modifier = Modifier.height(16.dp))
        }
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
                    probeOutput!!,
                    style = MaterialTheme.typography.bodySmall,
                    fontFamily = FontFamily.Monospace,
                    modifier = Modifier.verticalScroll(rememberScrollState()),
                )
            }
        )
    }
}

@Composable
private fun SwitchRow(label: String, checked: Boolean, onCheckedChange: (Boolean) -> Unit) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Text(label, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.weight(1f))
        Switch(checked = checked, onCheckedChange = onCheckedChange)
    }
}
