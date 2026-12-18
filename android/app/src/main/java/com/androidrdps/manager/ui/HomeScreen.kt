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
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.VolumeUp
import androidx.compose.material.icons.rounded.Bedtime
import androidx.compose.material.icons.rounded.DesktopWindows
import androidx.compose.material.icons.rounded.Home
import androidx.compose.material.icons.rounded.Mouse
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material.icons.rounded.PowerSettingsNew
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.ScreenRotation
import androidx.compose.material.icons.rounded.Security
import androidx.compose.material.icons.rounded.Stop
import androidx.compose.material.icons.rounded.Sync
import androidx.compose.material.icons.rounded.ViewCarousel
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
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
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
import com.androidrdps.manager.ShizukuStatus

private enum class HomeQuickPicker {
    FPS,
    BITRATE,
    CANVAS,
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun HomeScreen(
    status: RdpsStatusSnapshot,
    isRefreshing: Boolean,
    busy: Boolean,
    bottomPadding: Dp,
    onRefresh: () -> Unit,
    onStart: () -> Unit,
    onRequestShizuku: () -> Unit,
    onReload: () -> Unit,
    onStop: () -> Unit,
    onCopyText: (label: String, text: String) -> Unit,
    onUpdateConfig: (RdpsStatusSnapshot.() -> RdpsStatusSnapshot) -> Unit,
    onOpenPasswordDialog: () -> Unit,
) {
    val scrollBehavior = TopAppBarDefaults.exitUntilCollapsedScrollBehavior()
    var showPowerMenu by remember { mutableStateOf(false) }
    var quickPicker by remember { mutableStateOf<HomeQuickPicker?>(null) }
    var activeShortcutSheet by remember { mutableStateOf<ShortcutSheetRequest?>(null) }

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
                Box {
                    IconButton(enabled = !busy, onClick = { showPowerMenu = true }) {
                        Icon(Icons.Rounded.PowerSettingsNew, contentDescription = "服务控制")
                    }
                    DropdownMenu(
                        expanded = showPowerMenu,
                        onDismissRequest = { showPowerMenu = false },
                    ) {
                        DropdownMenuItem(
                            text = { Text("刷新状态") },
                            leadingIcon = { Icon(Icons.Rounded.Refresh, null) },
                            onClick = {
                                showPowerMenu = false
                                onRefresh()
                            },
                        )
                        DropdownMenuItem(
                            text = { Text("启动服务") },
                            leadingIcon = { Icon(Icons.Rounded.PlayArrow, null) },
                            onClick = {
                                showPowerMenu = false
                                onStart()
                            },
                        )
                        DropdownMenuItem(
                            text = { Text("热重载配置") },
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

        PullToRefreshBox(
            isRefreshing = isRefreshing,
            onRefresh = onRefresh,
            modifier = Modifier.fillMaxSize(),
        ) {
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
                        onRequestShizuku = onRequestShizuku,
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

                // 3-column Expressive Enum Tiles (tap directly to switch FPS / Bitrate / Canvas Mode)
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    ExpressiveStatTile(
                        value = RdpsEnumChoices.formatFpsTile(status.fps),
                        label = "目标帧率",
                        onClick = { if (!busy) quickPicker = HomeQuickPicker.FPS },
                        modifier = Modifier.weight(1f),
                    )
                    ExpressiveStatTile(
                        value = RdpsEnumChoices.formatBitrateTile(status.bitrateKbps),
                        label = "编码码率",
                        onClick = { if (!busy) quickPicker = HomeQuickPicker.BITRATE },
                        modifier = Modifier.weight(1f),
                    )
                    ExpressiveStatTile(
                        value = if (status.canvasMode == "device") "Device" else "Client",
                        label = "画布模式",
                        onClick = { if (!busy) quickPicker = HomeQuickPicker.CANVAS },
                        modifier = Modifier.weight(1f),
                    )
                }

                // Connection details
                SpecSheetCard(
                    rows = listOf(
                        SpecRow(
                            label = "连接地址（点击复制）",
                            value = "${status.localIpv4}:${status.port}",
                            monospace = true,
                            onClick = { onCopyText("连接地址", "${status.localIpv4}:${status.port}") },
                        ),
                        SpecRow(
                            label = "登录账号（点击修改密码）",
                            value = if (status.credentialsConfigured) {
                                "${status.username} · CredSSP/NTLMv2 已启用"
                            } else {
                                "未配置密码，点此立即设置"
                            },
                            onClick = onOpenPasswordDialog,
                        ),
                    )
                )

                // Daily display, audio & cursor controls (zero duplication — no separate Display tab!)
                SectionHeading("显示、音频与光标")
                SegmentedColumn(
                    items = listOf(
                        {
                            SegmentedSwitchRow(
                                icon = Icons.AutoMirrored.Rounded.VolumeUp,
                                title = "系统音频转发 (RDPSND)",
                                subtitle = "通过标准 RDP 通道将手机声音实时传到电脑，关闭恢复手机外放",
                                checked = status.audioEnabled,
                                enabled = !busy,
                                onCheckedChange = { checked ->
                                    onUpdateConfig { copy(audioEnabled = checked) }
                                },
                            )
                        },
                        {
                            SegmentedSwitchRow(
                                icon = Icons.Rounded.Mouse,
                                title = "安卓流内光标",
                                subtitle = "顶层无障碍光标，实时可见且不拦截点击",
                                checked = status.androidCursor,
                                enabled = !busy,
                                onCheckedChange = { checked ->
                                    onUpdateConfig { copy(androidCursor = checked) }
                                },
                            )
                        },
                        {
                            SegmentedSwitchRow(
                                icon = Icons.Rounded.DesktopWindows,
                                title = "Windows 本地光标",
                                subtitle = "在 mstsc 窗口内保留 0ms 本地鼠标指针",
                                checked = status.clientCursor,
                                enabled = !busy,
                                onCheckedChange = { checked ->
                                    onUpdateConfig { copy(clientCursor = checked) }
                                },
                            )
                        },
                        {
                            SegmentedSwitchRow(
                                icon = Icons.Rounded.Bedtime,
                                title = "会话期间关闭物理屏幕",
                                subtitle = "连入时熄灭手机屏幕省电防烧屏，断开自动亮屏",
                                checked = status.turnScreenOff,
                                enabled = !busy,
                                onCheckedChange = { checked ->
                                    onUpdateConfig { copy(turnScreenOff = checked) }
                                },
                            )
                        },
                    )
                )

                // Three-button navigation & rotation shortcuts
                SectionHeading("三大金刚与旋转快捷键")
                SegmentedColumn(
                    items = listOf(
                        {
                            SegmentedActionRow(
                                icon = Icons.AutoMirrored.Rounded.ArrowBack,
                                title = "返回 (Back)",
                                subtitle = RdpsEnumChoices.formatShortcutDisplay(status.shortcutBack),
                                enabled = !busy,
                                onClick = {
                                    activeShortcutSheet = ShortcutSheetRequest(
                                        title = "返回 (Back) 快捷键",
                                        currentSpec = status.shortcutBack,
                                        presets = listOf("Esc", "Alt", "Alt+Left", "F1", "Backspace"),
                                        onConfirm = { spec -> onUpdateConfig { copy(shortcutBack = spec) } },
                                    )
                                },
                            )
                        },
                        {
                            SegmentedActionRow(
                                icon = Icons.Rounded.Home,
                                title = "主页 (Home)",
                                subtitle = RdpsEnumChoices.formatShortcutDisplay(status.shortcutHome),
                                enabled = !busy,
                                onClick = {
                                    activeShortcutSheet = ShortcutSheetRequest(
                                        title = "主页 (Home) 快捷键",
                                        currentSpec = status.shortcutHome,
                                        presets = listOf("Win", "Alt", "Alt+Home", "Ctrl+Alt+H", "F2"),
                                        onConfirm = { spec -> onUpdateConfig { copy(shortcutHome = spec) } },
                                    )
                                },
                            )
                        },
                        {
                            SegmentedActionRow(
                                icon = Icons.Rounded.ViewCarousel,
                                title = "多任务 (Recents)",
                                subtitle = RdpsEnumChoices.formatShortcutDisplay(status.shortcutRecents),
                                enabled = !busy,
                                onClick = {
                                    activeShortcutSheet = ShortcutSheetRequest(
                                        title = "多任务 (Recents) 快捷键",
                                        currentSpec = status.shortcutRecents,
                                        presets = listOf("Menu", "Alt+Up", "Ctrl+Alt+Tab", "F3", "Tab"),
                                        onConfirm = { spec -> onUpdateConfig { copy(shortcutRecents = spec) } },
                                    )
                                },
                            )
                        },
                        {
                            SegmentedActionRow(
                                icon = Icons.Rounded.ScreenRotation,
                                title = "横竖屏无缝切换",
                                subtitle = RdpsEnumChoices.formatShortcutDisplay(status.rotationShortcut),
                                enabled = !busy,
                                onClick = {
                                    activeShortcutSheet = ShortcutSheetRequest(
                                        title = "横竖屏切换快捷键",
                                        currentSpec = status.rotationShortcut,
                                        presets = listOf("F4", "Ctrl+Alt+Shift+R", "Alt+R", "F11"),
                                        onConfirm = { spec -> onUpdateConfig { copy(rotationShortcut = spec) } },
                                    )
                                },
                            )
                        },
                    )
                )

                Spacer(modifier = Modifier.height(bottomPadding + 12.dp))
            }
        }
    }

    when (quickPicker) {
        HomeQuickPicker.FPS -> EnumPickerSheet(
            title = "目标帧率",
            selectedValue = status.fps,
            choices = RdpsEnumChoices.fpsOptions,
            onDismiss = { quickPicker = null },
            onSelect = { fps -> onUpdateConfig { copy(fps = fps) } },
        )

        HomeQuickPicker.BITRATE -> EnumPickerSheet(
            title = "视频码率",
            selectedValue = status.bitrateKbps,
            choices = RdpsEnumChoices.bitrateOptions,
            onDismiss = { quickPicker = null },
            onSelect = { kbps -> onUpdateConfig { copy(bitrateKbps = kbps) } },
        )

        HomeQuickPicker.CANVAS -> EnumPickerSheet(
            title = "画布适配模式",
            selectedValue = status.canvasMode,
            choices = RdpsEnumChoices.canvasModes,
            onDismiss = { quickPicker = null },
            onSelect = { mode -> onUpdateConfig { copy(canvasMode = mode) } },
        )

        null -> {}
    }

    activeShortcutSheet?.let { req ->
        ShortcutPickerSheet(
            request = req,
            onDismiss = { activeShortcutSheet = null },
        )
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
    onRequestShizuku: () -> Unit,
) {
    val outlineColor = MaterialTheme.colorScheme.outline
    val needShizukuPerm = status.shizukuStatus == ShizukuStatus.NEED_PERMISSION
    val shizukuReady = status.shizukuStatus == ShizukuStatus.READY
    val accentColor = when {
        shizukuReady -> MaterialTheme.colorScheme.primary
        needShizukuPerm -> MaterialTheme.colorScheme.tertiary
        else -> MaterialTheme.colorScheme.error
    }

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
                    imageVector = if (shizukuReady || needShizukuPerm) Icons.Rounded.Security else Icons.Rounded.Warning,
                    contentDescription = null,
                    tint = accentColor,
                    modifier = Modifier.size(18.dp),
                )
                Text(
                    text = when {
                        shizukuReady -> "Shizuku 免 Root 已就绪"
                        needShizukuPerm -> "检测到 Shizuku，点击下方授权即可免 Root 启动"
                        else -> "RDP 服务尚未启动"
                    },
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
                if (needShizukuPerm) {
                    Button(enabled = !busy, onClick = onRequestShizuku) {
                        Icon(Icons.Rounded.Security, null, modifier = Modifier.size(18.dp))
                        Text("授权 Shizuku", modifier = Modifier.padding(start = 4.dp))
                    }
                } else {
                    Button(enabled = !busy, onClick = onStart) {
                        Icon(Icons.Rounded.PlayArrow, null, modifier = Modifier.size(18.dp))
                        Text("启动服务", modifier = Modifier.padding(start = 4.dp))
                    }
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
