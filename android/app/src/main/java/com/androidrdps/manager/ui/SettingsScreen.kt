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
import androidx.compose.material.icons.rounded.Shield
import androidx.compose.material.icons.rounded.Stop
import androidx.compose.material.icons.rounded.Sync
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.LargeTopAppBar
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import com.androidrdps.manager.RdpsStatusSnapshot

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SettingsScreen(
    status: RdpsStatusSnapshot,
    busy: Boolean,
    bottomPadding: Dp,
    onOpenPasswordDialog: () -> Unit,
    onExport: () -> Unit,
    onToggleAutostart: (Boolean) -> Unit,
    onStart: () -> Unit,
    onReload: () -> Unit,
    onStop: () -> Unit,
    onProbe: () -> Unit,
    onCopyText: (label: String, text: String) -> Unit,
) {
    val scrollBehavior = TopAppBarDefaults.exitUntilCollapsedScrollBehavior()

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
                            onCheckedChange = onToggleAutostart,
                        )
                    },
                    {
                        SegmentedActionRow(
                            icon = Icons.Rounded.PlayArrow,
                            title = "启动守护进程",
                            subtitle = if (status.running) "服务正在运行 (PID ${status.pid ?: "-"})" else "通过 Root 拉起后台 rdpsd",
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
                    SpecRow("运行模式兼容", "Root (KernelSU / SukiSU / APatch / Magisk) & 免 Root ADB"),
                )
            )

            Spacer(modifier = Modifier.height(bottomPadding + 12.dp))
        }
    }
}
