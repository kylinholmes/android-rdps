package com.androidrdps.manager.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.BugReport
import androidx.compose.material.icons.rounded.Download
import androidx.compose.material.icons.rounded.Key
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material.icons.rounded.RocketLaunch
import androidx.compose.material.icons.rounded.Router
import androidx.compose.material.icons.rounded.Shield
import androidx.compose.material.icons.rounded.Stop
import androidx.compose.material.icons.rounded.Sync
import androidx.compose.material.icons.rounded.TouchApp
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.LargeTopAppBar
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import com.androidrdps.manager.RdpsStatusSnapshot

private enum class SettingsEnumPicker {
    PORT,
    INPUT_BACKEND,
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SettingsScreen(
    status: RdpsStatusSnapshot,
    busy: Boolean,
    bottomPadding: Dp,
    onOpenPasswordDialog: () -> Unit,
    onExport: () -> Unit,
    onUpdateConfig: (RdpsStatusSnapshot.() -> RdpsStatusSnapshot) -> Unit,
    onEditCustomPort: (currentPort: String, onConfirm: (String) -> Unit) -> Unit,
    onStart: () -> Unit,
    onReload: () -> Unit,
    onStop: () -> Unit,
    onProbe: () -> Unit,
    onCopyText: (label: String, text: String) -> Unit,
) {
    val scrollBehavior = TopAppBarDefaults.exitUntilCollapsedScrollBehavior()
    var activePicker by remember { mutableStateOf<SettingsEnumPicker?>(null) }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .nestedScroll(scrollBehavior.nestedScrollConnection),
    ) {
        LargeTopAppBar(
            title = { Text("设置与安全", fontWeight = FontWeight.Bold) },
            colors = TopAppBarDefaults.largeTopAppBarColors(
                containerColor = MaterialTheme.colorScheme.surfaceContainer,
                scrolledContainerColor = MaterialTheme.colorScheme.surfaceContainer,
            ),
            scrollBehavior = scrollBehavior,
        )

        Column(
            modifier = Modifier
                .fillMaxSize()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            SectionHeading("认证与证书")
            SegmentedColumn(
                items = listOf(
                    {
                        SegmentedActionRow(
                            icon = Icons.Rounded.Key,
                            title = "设置 NLA 账号与密码",
                            subtitle = if (status.credentialsConfigured) {
                                "当前账号: ${status.username}（仅存 NT Hash，明文不落盘）"
                            } else {
                                "尚未配置密码，配置后自动启用 RDP 监听"
                            },
                            badge = if (status.credentialsConfigured) "已配置" else "未配置",
                            enabled = !busy,
                            onClick = onOpenPasswordDialog,
                        )
                    },
                    {
                        SegmentedActionRow(
                            icon = Icons.Rounded.Download,
                            title = "导出 .rdp 与 .cer 证书",
                            subtitle = "已内置 keyboardhook:i:2，窗口模式也可直通 Win/Alt 热键",
                            enabled = !busy,
                            onClick = onExport,
                        )
                    },
                    {
                        SegmentedActionRow(
                            icon = Icons.Rounded.Shield,
                            title = "复制 TLS SHA-256 指纹",
                            subtitle = status.tlsSha256.ifBlank { "证书尚未生成" },
                            enabled = status.tlsSha256.isNotBlank(),
                            onClick = { onCopyText("TLS SHA-256", status.tlsSha256) },
                        )
                    },
                )
            )

            SectionHeading("网络与输入")
            SegmentedColumn(
                items = listOf(
                    {
                        SegmentedActionRow(
                            icon = Icons.Rounded.Router,
                            title = "RDP 监听端口",
                            subtitle = if (status.port == 3389) "标准 RDP 端口" else "自定义监听端口",
                            badge = status.port.toString(),
                            badgeMonospace = true,
                            enabled = !busy,
                            onClick = { activePicker = SettingsEnumPicker.PORT },
                        )
                    },
                    {
                        SegmentedActionRow(
                            icon = Icons.Rounded.TouchApp,
                            title = "输入注入后端",
                            subtitle = when (status.inputBackend) {
                                "input_manager" -> "强制使用系统 InputManager"
                                "uinput" -> "使用内核 /dev/uinput（需 Root）"
                                else -> "自动选择最佳输入后端"
                            },
                            badge = RdpsEnumChoices.formatInputBackend(status.inputBackend),
                            enabled = !busy,
                            onClick = { activePicker = SettingsEnumPicker.INPUT_BACKEND },
                        )
                    },
                )
            )

            SectionHeading("后台服务与自启动")
            SegmentedColumn(
                items = listOf(
                    {
                        SegmentedSwitchRow(
                            icon = Icons.Rounded.RocketLaunch,
                            title = "开机自动启动",
                            subtitle = "Root 模块 service.sh 在系统启动完成后自动拉起 rdpsd",
                            checked = status.autostart,
                            enabled = !busy,
                            onCheckedChange = { checked ->
                                onUpdateConfig { copy(autostart = checked) }
                            },
                        )
                    },
                    {
                        SegmentedActionRow(
                            icon = Icons.Rounded.PlayArrow,
                            title = "启动守护进程",
                            subtitle = if (status.running) "服务正在运行 (PID ${status.pid ?: "-"})" else "通过 Shizuku 或 Root 拉起后台 rdpsd",
                            enabled = !busy,
                            onClick = onStart,
                        )
                    },
                    {
                        SegmentedActionRow(
                            icon = Icons.Rounded.Sync,
                            title = "热重载配置 (SIGHUP)",
                            subtitle = "重新加载 rdpsd.toml 而不中断当前 RDP 连接",
                            enabled = !busy,
                            onClick = onReload,
                        )
                    },
                    {
                        SegmentedActionRow(
                            icon = Icons.Rounded.Stop,
                            title = "停止守护进程",
                            subtitle = "安全关闭 RDP 监听与本机控制通道",
                            iconBg = MaterialTheme.colorScheme.errorContainer,
                            iconTint = MaterialTheme.colorScheme.onErrorContainer,
                            enabled = !busy,
                            onClick = onStop,
                        )
                    },
                )
            )

            SectionHeading("诊断与关于")
            SegmentedColumn(
                items = listOf(
                    {
                        SegmentedActionRow(
                            icon = Icons.Rounded.BugReport,
                            title = "ROM 兼容性自检",
                            subtitle = "探测虚拟屏、H.264 硬编、输入注入、旋转与息屏能力",
                            enabled = !busy,
                            onClick = onProbe,
                        )
                    },
                )
            )

            Spacer(modifier = Modifier.height(4.dp))

            SpecSheetCard(
                rows = listOf(
                    SpecRow("控制通道", status.controlChannel.ifBlank { "未连接" }),
                    SpecRow("应用版本", "Android RDPS Manager v0.1.0"),
                    SpecRow("协议与视频管线", "RDP 10.7 · CredSSP/NTLMv2 · GPU Surface → AVC420"),
                    SpecRow("运行模式兼容", "Shizuku 免 Root · Root (KernelSU / SukiSU / APatch / Magisk)"),
                )
            )

            Spacer(modifier = Modifier.height(bottomPadding + 12.dp))
        }
    }

    when (activePicker) {
        SettingsEnumPicker.PORT -> EnumPickerSheet(
            title = "RDP 监听端口",
            selectedValue = status.port,
            choices = RdpsEnumChoices.portOptions,
            onDismiss = { activePicker = null },
            onSelect = { port -> onUpdateConfig { copy(port = port) } },
            extraActionLabel = "自定义端口号…",
            onExtraAction = {
                onEditCustomPort(status.port.toString()) { raw ->
                    raw.toIntOrNull()?.let { p ->
                        onUpdateConfig { copy(port = p.coerceIn(1, 65535)) }
                    }
                }
            },
        )

        SettingsEnumPicker.INPUT_BACKEND -> EnumPickerSheet(
            title = "输入注入后端",
            selectedValue = status.inputBackend,
            choices = RdpsEnumChoices.inputBackends,
            onDismiss = { activePicker = null },
            onSelect = { backend -> onUpdateConfig { copy(inputBackend = backend) } },
        )

        null -> {}
    }
}
