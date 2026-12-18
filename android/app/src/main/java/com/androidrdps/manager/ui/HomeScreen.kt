package com.androidrdps.manager.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.BugReport
import androidx.compose.material.icons.rounded.Download
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material.icons.rounded.PowerSettingsNew
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Security
import androidx.compose.material.icons.rounded.Stop
import androidx.compose.material.icons.rounded.Sync
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.Button
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LargeTopAppBar
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import com.androidrdps.manager.RdpsStatusSnapshot

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun HomeScreen(
    status: RdpsStatusSnapshot,
    busy: Boolean,
    bottomPadding: Dp,
    onRefresh: () -> Unit,
    onStart: () -> Unit,
    onReload: () -> Unit,
    onStop: () -> Unit,
    onProbe: () -> Unit,
    onExport: () -> Unit,
    onCopyText: (label: String, text: String) -> Unit,
    onNavigateToDisplay: () -> Unit,
    onNavigateToSettings: () -> Unit,
) {
    val scrollBehavior = TopAppBarDefaults.exitUntilCollapsedScrollBehavior()
    var showPowerMenu by remember { mutableStateOf(false) }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .nestedScroll(scrollBehavior.nestedScrollConnection),
    ) {
        LargeTopAppBar(
            title = {
                Text(
                    text = "Android RDPS",
                    fontWeight = FontWeight.Bold,
                )
            },
            actions = {
                IconButton(enabled = !busy, onClick = onRefresh) {
                    Icon(Icons.Rounded.Refresh, contentDescription = "刷新状态")
                }
                Box {
                    IconButton(enabled = !busy, onClick = { showPowerMenu = true }) {
                        Icon(Icons.Rounded.PowerSettingsNew, contentDescription = "服务控制")
                    }
                    DropdownMenu(
                        expanded = showPowerMenu,
                        onDismissRequest = { showPowerMenu = false },
                    ) {
                        DropdownMenuItem(
                            text = { Text("启动服务") },
                            leadingIcon = { Icon(Icons.Rounded.PlayArrow, null) },
                            onClick = {
                                showPowerMenu = false
                                onStart()
                            },
                        )
                        DropdownMenuItem(
                            text = { Text("热重载配置 (SIGHUP)") },
                            leadingIcon = { Icon(Icons.Rounded.Sync, null) },
                            onClick = {
                                showPowerMenu = false
                                onReload()
                            },
                        )
                        DropdownMenuItem(
                            text = { Text("停止服务") },
                            leadingIcon = { Icon(Icons.Rounded.Stop, null) },
                            onClick = {
                                showPowerMenu = false
                                onStop()
                            },
                        )
                    }
                }
            },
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
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            if (status.running) {
                ActiveHeroStatusCard(
                    status = status,
                    onClick = {
                        onCopyText("连接地址", "${status.localIpv4}:${status.port}")
                    },
                )
            } else {
                InactiveHeroStatusCard(
                    status = status,
                    busy = busy,
                    onStart = onStart,
                )
            }

            if (!status.rawError.isNullOrBlank()) {
                TonalCard(
                    containerColor = MaterialTheme.colorScheme.errorContainer,
                    contentColor = MaterialTheme.colorScheme.onErrorContainer,
                    shape = RoundedCornerShape(20.dp),
                ) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 16.dp, vertical = 12.dp),
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                        verticalAlignment = Alignment.Top,
                    ) {
                        Icon(
                            imageVector = Icons.Rounded.Warning,
                            contentDescription = null,
                            modifier = Modifier.padding(top = 2.dp).size(18.dp),
                        )
                        Text(
                            text = status.rawError,
                            style = MaterialTheme.typography.bodySmall,
                        )
                    }
                }
            }

            // 3-column Expressive Stat Tiles (inspired by SukiSU-Nova StatsRow)
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                ExpressiveStatTile(
                    value = "${status.fps} FPS",
                    label = "目标帧率",
                    onClick = onNavigateToDisplay,
                    modifier = Modifier.weight(1f),
                )
                ExpressiveStatTile(
                    value = "${status.bitrateKbps / 1000}M",
                    label = "编码码率",
                    onClick = onNavigateToDisplay,
                    modifier = Modifier.weight(1f),
                )
                ExpressiveStatTile(
                    value = if (status.canvasMode == "device") "Device" else "Client",
                    label = "画布模式",
                    onClick = onNavigateToDisplay,
                    modifier = Modifier.weight(1f),
                )
            }

            // Connection & System SpecSheet
            val specRows = buildList {
                add(
                    SpecRow(
                        label = "RDP 监听端点（点击复制）",
                        value = "${status.localIpv4}:${status.port}",
                        monospace = true,
                        onClick = { onCopyText("RDP 端点", "${status.localIpv4}:${status.port}") },
                    )
                )
                add(
                    SpecRow(
                        label = "控制通道",
                        value = status.controlChannel.ifBlank { "未连接" },
                    )
                )
                add(
                    SpecRow(
                        label = "NLA 认证账号",
                        value = if (status.credentialsConfigured) {
                            "${status.username} · CredSSP/NTLMv2 已启用"
                        } else {
                            "未配置密码（请前往「设置」页配置）"
                        },
                        onClick = onNavigateToSettings,
                    )
                )
                if (status.tlsSha256.isNotBlank()) {
                    add(
                        SpecRow(
                            label = "TLS 证书 SHA-256 指纹（点击复制）",
                            value = status.tlsSha256,
                            monospace = true,
                            onClick = { onCopyText("TLS SHA-256", status.tlsSha256) },
                        )
                    )
                }
                add(
                    SpecRow(
                        label = "输入后端 / 物理息屏",
                        value = "${status.inputBackend} · 息屏投屏${if (status.turnScreenOff) "已开启" else "关闭"}",
                        onClick = onNavigateToDisplay,
                    )
                )
            }
            SpecSheetCard(rows = specRows)

            // Quick Actions SegmentedColumn
            SectionHeading("快捷操作")
            SegmentedColumn(
                items = listOf(
                    {
                        SegmentedActionRow(
                            icon = Icons.Rounded.Sync,
                            title = "热重载配置 (SIGHUP)",
                            subtitle = "立即生效快捷键、光标与凭据变更，不断开当前会话",
                            enabled = !busy,
                            onClick = onReload,
                        )
                    },
                    {
                        SegmentedActionRow(
                            icon = Icons.Rounded.BugReport,
                            title = "ROM 兼容性自检",
                            subtitle = "探测虚拟屏、H.264 硬编、输入注入、旋转与息屏能力",
                            enabled = !busy,
                            onClick = onProbe,
                        )
                    },
                    {
                        SegmentedActionRow(
                            icon = Icons.Rounded.Download,
                            title = "导出 .rdp 与 .cer 证书",
                            subtitle = "保存至 Download/，双击即可在 Windows mstsc 连接",
                            enabled = !busy,
                            onClick = onExport,
                        )
                    },
                )
            )

            Spacer(modifier = Modifier.height(bottomPadding + 12.dp))
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ActiveHeroStatusCard(
    status: RdpsStatusSnapshot,
    onClick: () -> Unit,
) {
    val containerColor = MaterialTheme.colorScheme.primary
    val contentColor = MaterialTheme.colorScheme.onPrimary

    TonalCard(
        modifier = Modifier.fillMaxWidth(),
        containerColor = containerColor,
        contentColor = contentColor,
        shape = HeroCardShape,
        onClick = onClick,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .drawBehind { drawOrbitalRings(contentColor.copy(alpha = 0.16f)) }
                .heightIn(min = 188.dp)
                .padding(22.dp),
            verticalArrangement = Arrangement.SpaceBetween,
        ) {
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                StatusTag(
                    label = if (status.credentialsConfigured) "NLA 已就绪" else "待配置密码",
                    backgroundColor = contentColor,
                    contentColor = containerColor,
                    icon = Icons.Rounded.Security,
                )
                StatusTag(
                    label = "AVC420 GPU",
                    backgroundColor = contentColor.copy(alpha = 0.2f),
                    contentColor = contentColor,
                )
                if (status.controlChannel.contains("免 Root")) {
                    StatusTag(
                        label = "免 Root 通道",
                        backgroundColor = MaterialTheme.colorScheme.tertiaryContainer,
                        contentColor = MaterialTheme.colorScheme.onTertiaryContainer,
                    )
                }
            }

            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(
                    text = if (status.credentialsConfigured) "运行中" else "待机中",
                    style = MaterialTheme.typography.displaySmall,
                    fontWeight = FontWeight.Black,
                )
                Text(
                    text = "${status.localIpv4}:${status.port}  ·  PID ${status.pid ?: "-"}",
                    style = MaterialTheme.typography.bodyMedium,
                    fontFamily = FontFamily.Monospace,
                    color = contentColor.copy(alpha = 0.88f),
                )
            }
        }
    }
}

@Composable
private fun InactiveHeroStatusCard(
    status: RdpsStatusSnapshot,
    busy: Boolean,
    onStart: () -> Unit,
) {
    val outlineColor = MaterialTheme.colorScheme.outline
    val accentColor = MaterialTheme.colorScheme.error

    Surface(
        modifier = Modifier.fillMaxWidth(),
        shape = HeroCardShape,
        color = MaterialTheme.colorScheme.surfaceBright,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .drawBehind { drawDashedHeroBorder(outlineColor.copy(alpha = 0.6f)) }
                .heightIn(min = 188.dp)
                .padding(22.dp),
            verticalArrangement = Arrangement.SpaceBetween,
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    imageVector = Icons.Rounded.Warning,
                    contentDescription = null,
                    tint = accentColor,
                    modifier = Modifier.size(18.dp),
                )
                Text(
                    text = "RDP 服务尚未启动",
                    style = MaterialTheme.typography.bodyMedium,
                    color = accentColor,
                )
            }

            Text(
                text = "未运行",
                style = MaterialTheme.typography.displaySmall,
                fontWeight = FontWeight.Black,
                color = MaterialTheme.colorScheme.onSurface,
            )

            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Button(enabled = !busy, onClick = onStart) {
                    Icon(Icons.Rounded.PlayArrow, null, modifier = Modifier.size(18.dp))
                    Text("启动服务", modifier = Modifier.padding(start = 4.dp))
                }
                Text(
                    text = "${status.localIpv4}:${status.port}",
                    style = MaterialTheme.typography.bodySmall,
                    fontFamily = FontFamily.Monospace,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

@Composable
private fun ExpressiveStatTile(
    value: String,
    label: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    TonalCard(
        modifier = modifier,
        shape = StatTileShape,
        containerColor = MaterialTheme.colorScheme.surfaceBright,
        onClick = onClick,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .height(86.dp)
                .padding(14.dp),
            verticalArrangement = Arrangement.SpaceBetween,
        ) {
            Text(
                text = value,
                style = MaterialTheme.typography.titleLarge,
                fontWeight = FontWeight.ExtraBold,
                color = MaterialTheme.colorScheme.onSurface,
                maxLines = 1,
            )
            Text(
                text = label,
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
            )
        }
    }
}

private fun DrawScope.drawOrbitalRings(color: Color) {
    val center = Offset(size.width - 26.dp.toPx(), 38.dp.toPx())
    val stroke = 2.dp.toPx()
    drawCircle(color = color, radius = 112.dp.toPx(), center = center, style = Stroke(stroke))
    drawCircle(
        color = color,
        radius = 84.dp.toPx(),
        center = center,
        style = Stroke(stroke, pathEffect = PathEffect.dashPathEffect(floatArrayOf(4.dp.toPx(), 8.dp.toPx()))),
    )
    drawCircle(color = color, radius = 56.dp.toPx(), center = center, style = Stroke(stroke))
    drawCircle(color = color, radius = 12.dp.toPx(), center = center)
}

private fun DrawScope.drawDashedHeroBorder(color: Color) {
    val stroke = 1.75.dp.toPx()
    val radius = 28.dp.toPx() - stroke / 2
    drawRoundRect(
        color = color,
        topLeft = Offset(stroke / 2, stroke / 2),
        size = size.copy(width = size.width - stroke, height = size.height - stroke),
        cornerRadius = CornerRadius(radius, radius),
        style = Stroke(stroke, pathEffect = PathEffect.dashPathEffect(floatArrayOf(8.dp.toPx(), 6.dp.toPx()))),
    )
}
