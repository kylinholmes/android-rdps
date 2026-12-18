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

private enum class ActiveEnumPicker {
    CANVAS,
    FPS,
    BITRATE,
    PORT,
    INPUT_BACKEND,
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun DisplayControlScreen(
    status: RdpsStatusSnapshot,
    busy: Boolean,
    bottomPadding: Dp,
    onUpdateConfig: (RdpsStatusSnapshot.() -> RdpsStatusSnapshot) -> Unit,
    onEditCustomPort: (currentPort: String, onConfirm: (String) -> Unit) -> Unit,
) {
    val scrollBehavior = TopAppBarDefaults.exitUntilCollapsedScrollBehavior()
    var activePicker by remember { mutableStateOf<ActiveEnumPicker?>(null) }
    var activeShortcutSheet by remember { mutableStateOf<ShortcutSheetRequest?>(null) }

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
                                "紧凑窗口（零黑边，按手机比例显示）"
                            } else {
                                "自适应窗口（支持拖拽 mstsc 窗口大小）"
                            },
                            badge = if (status.canvasMode == "device") "Device" else "Client",
                            enabled = !busy,
                            onClick = { activePicker = ActiveEnumPicker.CANVAS },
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
                            subtitle = "下次连接生效",
                            badge = "${status.fps} FPS",
                            badgeMonospace = true,
                            enabled = !busy,
                            onClick = { activePicker = ActiveEnumPicker.FPS },
                        )
                    },
                    {
                        SegmentedActionRow(
                            icon = Icons.Rounded.HighQuality,
                            title = "视频码率",
                            subtitle = "自动按编码器上限钳位",
                            badge = formatBitrateLabel(status.bitrateKbps),
                            badgeMonospace = true,
                            enabled = !busy,
                            onClick = { activePicker = ActiveEnumPicker.BITRATE },
                        )
                    },
                    {
                        SegmentedActionRow(
                            icon = Icons.Rounded.Router,
                            title = "RDP 监听端口",
                            subtitle = if (status.port == 3389) "标准 RDP 端口" else "自定义监听端口",
                            badge = status.port.toString(),
                            badgeMonospace = true,
                            enabled = !busy,
                            onClick = { activePicker = ActiveEnumPicker.PORT },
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
                            badge = formatInputBackendLabel(status.inputBackend),
                            enabled = !busy,
                            onClick = { activePicker = ActiveEnumPicker.INPUT_BACKEND },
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
                            subtitle = formatShortcutDisplay(status.shortcutBack),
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
                            subtitle = formatShortcutDisplay(status.shortcutHome),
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
                            subtitle = formatShortcutDisplay(status.shortcutRecents),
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
                            subtitle = formatShortcutDisplay(status.rotationShortcut),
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

    when (activePicker) {
        ActiveEnumPicker.CANVAS -> EnumPickerSheet(
            title = "画布适配模式",
            selectedValue = status.canvasMode,
            choices = RdpsEnumChoices.canvasModes,
            onDismiss = { activePicker = null },
            onSelect = { mode -> onUpdateConfig { copy(canvasMode = mode) } },
        )

        ActiveEnumPicker.FPS -> EnumPickerSheet(
            title = "目标帧率",
            selectedValue = status.fps,
            choices = RdpsEnumChoices.fpsOptions,
            onDismiss = { activePicker = null },
            onSelect = { fps -> onUpdateConfig { copy(fps = fps) } },
        )

        ActiveEnumPicker.BITRATE -> EnumPickerSheet(
            title = "视频码率",
            selectedValue = status.bitrateKbps,
            choices = RdpsEnumChoices.bitrateOptions,
            onDismiss = { activePicker = null },
            onSelect = { kbps -> onUpdateConfig { copy(bitrateKbps = kbps) } },
        )

        ActiveEnumPicker.PORT -> EnumPickerSheet(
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

        ActiveEnumPicker.INPUT_BACKEND -> EnumPickerSheet(
            title = "输入注入后端",
            selectedValue = status.inputBackend,
            choices = RdpsEnumChoices.inputBackends,
            onDismiss = { activePicker = null },
            onSelect = { backend -> onUpdateConfig { copy(inputBackend = backend) } },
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

private fun formatBitrateLabel(kbps: Int): String =
    if (kbps >= 1000 && kbps % 1000 == 0) "${kbps / 1000} Mbps" else "$kbps kbps"

private fun formatInputBackendLabel(raw: String): String = when (raw) {
    "auto" -> "Auto"
    "input_manager" -> "InputManager"
    "uinput" -> "uinput"
    else -> raw
}

private fun formatShortcutDisplay(spec: String): String {
    val clean = spec.trim()
    if (clean.isEmpty() || clean.equals("none", ignoreCase = true) || clean.equals("disabled", ignoreCase = true)) {
        return "已禁用"
    }
    return clean.split('|', ',').map { it.trim() }.filter { it.isNotEmpty() }.joinToString("  ·  ")
}
