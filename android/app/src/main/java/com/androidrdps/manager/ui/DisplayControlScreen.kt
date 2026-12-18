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
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.AspectRatio
import androidx.compose.material.icons.rounded.Bedtime
import androidx.compose.material.icons.rounded.DesktopWindows
import androidx.compose.material.icons.rounded.HighQuality
import androidx.compose.material.icons.rounded.Home
import androidx.compose.material.icons.rounded.Keyboard
import androidx.compose.material.icons.rounded.Mouse
import androidx.compose.material.icons.rounded.Router
import androidx.compose.material.icons.rounded.ScreenRotation
import androidx.compose.material.icons.rounded.Speed
import androidx.compose.material.icons.rounded.TouchApp
import androidx.compose.material.icons.rounded.ViewCarousel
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
fun DisplayControlScreen(
    status: RdpsStatusSnapshot,
    busy: Boolean,
    bottomPadding: Dp,
    onUpdateConfig: (RdpsStatusSnapshot.() -> RdpsStatusSnapshot) -> Unit,
    onEditField: (title: String, currentValue: String, hint: String, numeric: Boolean, onConfirm: (String) -> Unit) -> Unit,
) {
    val scrollBehavior = TopAppBarDefaults.exitUntilCollapsedScrollBehavior()

    Column(
        modifier = Modifier
            .fillMaxSize()
            .nestedScroll(scrollBehavior.nestedScrollConnection),
    ) {
        LargeTopAppBar(
            title = { Text("画面与控制", fontWeight = FontWeight.Bold) },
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
            SectionHeading("显示与光标")
            SegmentedColumn(
                items = listOf(
                    {
                        SegmentedActionRow(
                            icon = Icons.Rounded.AspectRatio,
                            title = "画布适配模式",
                            subtitle = if (status.canvasMode == "device") {
                                "Device 紧凑窗口（零黑边，按手机比例自适应）"
                            } else {
                                "Client 窗口模式（铺满 mstsc 窗口，支持动态拖拽尺寸）"
                            },
                            badge = if (status.canvasMode == "device") "Device" else "Client",
                            enabled = !busy,
                            onClick = {
                                val next = if (status.canvasMode == "device") "client" else "device"
                                onUpdateConfig { copy(canvasMode = next) }
                            },
                        )
                    },
                    {
                        SegmentedSwitchRow(
                            icon = Icons.Rounded.Mouse,
                            title = "安卓流内光标",
                            subtitle = "在安卓顶层绘制无障碍光标（实时可见且不拦截点击）",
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
                            subtitle = "在 mstsc 窗口内保留 0ms 零延迟本地鼠标指针",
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

            SectionHeading("视频编码与输入")
            SegmentedColumn(
                items = listOf(
                    {
                        SegmentedActionRow(
                            icon = Icons.Rounded.Speed,
                            title = "目标帧率",
                            subtitle = "范围 1 – 120 FPS（下次连接生效）",
                            badge = "${status.fps} FPS",
                            badgeMonospace = true,
                            enabled = !busy,
                            onClick = {
                                onEditField("目标帧率 (FPS)", status.fps.toString(), "30 或 60", true) { raw ->
                                    raw.toIntOrNull()?.let { v ->
                                        onUpdateConfig { copy(fps = v.coerceIn(1, 120)) }
                                    }
                                }
                            },
                        )
                    },
                    {
                        SegmentedActionRow(
                            icon = Icons.Rounded.HighQuality,
                            title = "视频码率",
                            subtitle = "建议 12000 – 20000 kbps，软编自动按上限钳位",
                            badge = "${status.bitrateKbps} kbps",
                            badgeMonospace = true,
                            enabled = !busy,
                            onClick = {
                                onEditField("视频码率 (kbps)", status.bitrateKbps.toString(), "例如 16000", true) { raw ->
                                    raw.toIntOrNull()?.let { v ->
                                        onUpdateConfig { copy(bitrateKbps = v.coerceIn(200, 100000)) }
                                    }
                                }
                            },
                        )
                    },
                    {
                        SegmentedActionRow(
                            icon = Icons.Rounded.Router,
                            title = "RDP 监听端口",
                            subtitle = "默认 3389（修改端口后自动重建监听）",
                            badge = status.port.toString(),
                            badgeMonospace = true,
                            enabled = !busy,
                            onClick = {
                                onEditField("监听端口", status.port.toString(), "默认 3389", true) { raw ->
                                    raw.toIntOrNull()?.let { v ->
                                        onUpdateConfig { copy(port = v.coerceIn(1, 65535)) }
                                    }
                                }
                            },
                        )
                    },
                    {
                        SegmentedActionRow(
                            icon = Icons.Rounded.TouchApp,
                            title = "输入注入后端",
                            subtitle = "点按切换：Auto → InputManager → uinput（需 Root）",
                            badge = status.inputBackend,
                            badgeMonospace = true,
                            enabled = !busy,
                            onClick = {
                                val next = when (status.inputBackend) {
                                    "auto" -> "input_manager"
                                    "input_manager" -> "uinput"
                                    else -> "auto"
                                }
                                onUpdateConfig { copy(inputBackend = next) }
                            },
                        )
                    },
                )
            )

            SectionHeading("三大金刚与旋转快捷键")
            SegmentedColumn(
                items = listOf(
                    {
                        SegmentedActionRow(
                            icon = Icons.AutoMirrored.Rounded.ArrowBack,
                            title = "返回 (Back)",
                            subtitle = status.shortcutBack,
                            enabled = !busy,
                            onClick = {
                                onEditField("返回快捷键", status.shortcutBack, "用 | 分隔多个热键，如 Esc|Alt+Left|F1", false) { v ->
                                    onUpdateConfig { copy(shortcutBack = v.trim()) }
                                }
                            },
                        )
                    },
                    {
                        SegmentedActionRow(
                            icon = Icons.Rounded.Home,
                            title = "主页 (Home)",
                            subtitle = status.shortcutHome,
                            enabled = !busy,
                            onClick = {
                                onEditField("主页快捷键", status.shortcutHome, "如 Win|Ctrl+Alt+H|Alt+Home|F2", false) { v ->
                                    onUpdateConfig { copy(shortcutHome = v.trim()) }
                                }
                            },
                        )
                    },
                    {
                        SegmentedActionRow(
                            icon = Icons.Rounded.ViewCarousel,
                            title = "多任务 (Recents)",
                            subtitle = status.shortcutRecents,
                            enabled = !busy,
                            onClick = {
                                onEditField("多任务快捷键", status.shortcutRecents, "如 Menu|Ctrl+Alt+Tab|Alt+Up|F3", false) { v ->
                                    onUpdateConfig { copy(shortcutRecents = v.trim()) }
                                }
                            },
                        )
                    },
                    {
                        SegmentedActionRow(
                            icon = Icons.Rounded.ScreenRotation,
                            title = "横竖屏无缝切换",
                            subtitle = status.rotationShortcut,
                            enabled = !busy,
                            onClick = {
                                onEditField("横竖屏快捷键", status.rotationShortcut, "如 Ctrl+Alt+Shift+R|F4", false) { v ->
                                    onUpdateConfig { copy(rotationShortcut = v.trim()) }
                                }
                            },
                        )
                    },
                )
            )

            Spacer(modifier = Modifier.height(bottomPadding + 12.dp))
        }
    }
}
