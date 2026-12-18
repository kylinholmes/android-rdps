package com.androidrdps.manager.ui

import android.view.KeyEvent
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.focusable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Keyboard
import androidx.compose.material.icons.rounded.RadioButtonUnchecked
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.InputChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.isAltPressed
import androidx.compose.ui.input.key.isCtrlPressed
import androidx.compose.ui.input.key.isMetaPressed
import androidx.compose.ui.input.key.isShiftPressed
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp

data class EnumChoice<T>(
    val value: T,
    val title: String,
    val subtitle: String? = null,
    val badge: String? = null,
)

object RdpsEnumChoices {
    val canvasModes = listOf(
        EnumChoice("device", "Device 紧凑窗口（默认 / 推荐）", "零黑边，按手机屏幕比例 1:1 自适应缩放", "Device"),
        EnumChoice("client", "Client 自适应窗口", "随 mstsc 窗口自由缩放，适合全屏或分屏", "Client"),
    )

    val fpsOptions = listOf(
        EnumChoice(0, "Auto 自动（推荐）", "真机硬编自动 60 FPS，软编自动 30 FPS", "Auto"),
        EnumChoice(30, "30 FPS（省电）", "低发热与低带宽，日常文字操作足够", "30"),
        EnumChoice(60, "60 FPS（流畅）", "丝滑滑动与动画体验", "60"),
        EnumChoice(90, "90 FPS（高刷）", "适合高刷真机硬件编码器", "90"),
        EnumChoice(120, "120 FPS（极速）", "高负载，仅推荐旗舰硬件编码器", "120"),
    )

    val bitrateOptions = listOf(
        EnumChoice(0, "Auto 动态自适应（推荐）", "实时监测网络拥塞自动升降码率（4M–16M，不断流）", "Auto"),
        EnumChoice(8000, "8 Mbps（低带宽）", "适合远程 / 弱网环境", "8M"),
        EnumChoice(12000, "12 Mbps（均衡）", "清晰度与带宽平衡", "12M"),
        EnumChoice(16000, "16 Mbps（高清）", "文字锐利，局域网与 USB 高清定频", "16M"),
        EnumChoice(24000, "24 Mbps（超清）", "真机硬编高码率，细节极佳", "24M"),
    )

    val portOptions = listOf(
        EnumChoice(3389, "3389（默认标准端口）", "mstsc 无需额外填端口号即可直连", "默认"),
        EnumChoice(13389, "13389（备用高位端口）", "避免与局域网其他 RDP 端口冲突", "13389"),
    )

    val inputBackends = listOf(
        EnumChoice("auto", "Auto 自动（推荐）", "优先 InputManager，异常时自动回退", "Auto"),
        EnumChoice("input_manager", "InputManager", "免 Root 可用，原生坐标与滚轮", "IM"),
        EnumChoice("uinput", "uinput 内核虚拟设备", "需 Root，适合拦截模拟点击的魔改 ROM", "Root"),
    )

    fun formatFpsTile(fps: Int): String = if (fps == 0) "Auto" else "$fps FPS"

    fun formatBitrateTile(kbps: Int): String = when {
        kbps == 0 -> "Auto"
        kbps >= 1000 && kbps % 1000 == 0 -> "${kbps / 1000}M"
        else -> "${kbps}k"
    }

    fun formatInputBackend(raw: String): String = when (raw) {
        "auto" -> "Auto"
        "input_manager" -> "InputManager"
        "uinput" -> "uinput"
        else -> raw
    }

    fun formatShortcutDisplay(spec: String): String {
        val clean = spec.trim()
        if (clean.isEmpty() || clean.equals("none", ignoreCase = true) || clean.equals("disabled", ignoreCase = true)) {
            return "已禁用"
        }
        return clean.split('|', ',').map { it.trim() }.filter { it.isNotEmpty() }.joinToString("  ·  ")
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun <T> EnumPickerSheet(
    title: String,
    choices: List<EnumChoice<T>>,
    selectedValue: T,
    onDismiss: () -> Unit,
    onSelect: (T) -> Unit,
    extraActionLabel: String? = null,
    onExtraAction: (() -> Unit)? = null,
) {
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = MaterialTheme.colorScheme.surfaceContainer,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .navigationBarsPadding()
                .padding(horizontal = 16.dp)
                .padding(bottom = 20.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(
                text = title,
                style = MaterialTheme.typography.titleLarge,
                fontWeight = FontWeight.Bold,
                modifier = Modifier.padding(horizontal = 6.dp),
            )

            SegmentedColumn(
                items = choices.map { choice ->
                    {
                        val isSelected = choice.value == selectedValue
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .clickable {
                                    onSelect(choice.value)
                                    onDismiss()
                                }
                                .padding(horizontal = 16.dp, vertical = 14.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            Icon(
                                imageVector = if (isSelected) Icons.Rounded.CheckCircle else Icons.Rounded.RadioButtonUnchecked,
                                contentDescription = null,
                                tint = if (isSelected) {
                                    MaterialTheme.colorScheme.primary
                                } else {
                                    MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.6f)
                                },
                                modifier = Modifier.size(22.dp),
                            )
                            Column(
                                modifier = Modifier.weight(1f),
                                verticalArrangement = Arrangement.spacedBy(2.dp),
                            ) {
                                Text(
                                    text = choice.title,
                                    style = MaterialTheme.typography.titleSmall,
                                    fontWeight = if (isSelected) FontWeight.Bold else FontWeight.Medium,
                                    color = if (isSelected) {
                                        MaterialTheme.colorScheme.primary
                                    } else {
                                        MaterialTheme.colorScheme.onSurface
                                    },
                                )
                                if (!choice.subtitle.isNullOrBlank()) {
                                    Text(
                                        text = choice.subtitle,
                                        style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    )
                                }
                            }
                            if (!choice.badge.isNullOrBlank()) {
                                Surface(
                                    color = if (isSelected) {
                                        MaterialTheme.colorScheme.primaryContainer
                                    } else {
                                        MaterialTheme.colorScheme.surfaceContainerHigh
                                    },
                                    shape = RoundedCornerShape(10.dp),
                                ) {
                                    Text(
                                        text = choice.badge,
                                        style = MaterialTheme.typography.labelMedium,
                                        fontFamily = FontFamily.Monospace,
                                        color = if (isSelected) {
                                            MaterialTheme.colorScheme.onPrimaryContainer
                                        } else {
                                            MaterialTheme.colorScheme.onSurfaceVariant
                                        },
                                        modifier = Modifier.padding(horizontal = 9.dp, vertical = 4.dp),
                                    )
                                }
                            }
                        }
                    }
                }
            )

            if (extraActionLabel != null && onExtraAction != null) {
                OutlinedButton(
                    onClick = {
                        onDismiss()
                        onExtraAction()
                    },
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(extraActionLabel)
                }
            }
        }
    }
}

data class ShortcutSheetRequest(
    val title: String,
    val currentSpec: String,
    val presets: List<String>,
    val onConfirm: (String) -> Unit,
)

@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
fun ShortcutPickerSheet(
    request: ShortcutSheetRequest,
    onDismiss: () -> Unit,
) {
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val selectedCombos = remember(request) {
        mutableStateListOf<String>().apply {
            request.currentSpec
                .split('|', ',')
                .map { it.trim() }
                .filter { it.isNotEmpty() && !it.equals("none", ignoreCase = true) }
                .forEach { add(it) }
        }
    }

    var recording by remember { mutableStateOf(false) }
    val captureFocus = remember { FocusRequester() }

    var modCtrl by remember { mutableStateOf(false) }
    var modAlt by remember { mutableStateOf(false) }
    var modShift by remember { mutableStateOf(false) }
    var modWin by remember { mutableStateOf(false) }
    var pickedTrigger by remember { mutableStateOf("F1") }

    val triggerOptions = remember {
        listOf(
            "Esc", "Alt", "Win", "Menu", "Tab", "Home", "Space",
            "Left", "Right", "Up", "Down",
            "F1", "F2", "F3", "F4", "F5", "F6",
            "H", "R", "B",
        )
    }

    fun addCombo(combo: String) {
        val clean = combo.trim()
        if (clean.isNotEmpty() && selectedCombos.none { it.equals(clean, ignoreCase = true) }) {
            selectedCombos.add(clean)
        }
    }

    fun buildManualCombo(): String {
        val parts = mutableListOf<String>()
        if (modCtrl && !pickedTrigger.equals("Ctrl", ignoreCase = true)) parts.add("Ctrl")
        if (modAlt && !pickedTrigger.equals("Alt", ignoreCase = true)) parts.add("Alt")
        if (modShift && !pickedTrigger.equals("Shift", ignoreCase = true)) parts.add("Shift")
        if (modWin && !pickedTrigger.equals("Win", ignoreCase = true)) parts.add("Win")
        parts.add(pickedTrigger)
        return parts.joinToString("+")
    }

    LaunchedEffect(recording) {
        if (recording) {
            captureFocus.requestFocus()
        }
    }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = MaterialTheme.colorScheme.surfaceContainer,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .navigationBarsPadding()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp)
                .padding(bottom = 20.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth().padding(horizontal = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(
                    text = request.title,
                    style = MaterialTheme.typography.titleLarge,
                    fontWeight = FontWeight.Bold,
                )
                TextButton(onClick = { selectedCombos.clear() }) {
                    Text("清空 / 禁用")
                }
            }

            // 1. Currently active bindings
            Surface(
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(20.dp),
                color = MaterialTheme.colorScheme.surfaceBright,
            ) {
                Column(
                    modifier = Modifier.padding(14.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text(
                        text = "当前已绑定（点击 × 移除）",
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    if (selectedCombos.isEmpty()) {
                        Text(
                            text = "已禁用（不拦截任何按键）",
                            style = MaterialTheme.typography.bodyMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    } else {
                        FlowRow(
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                            verticalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            selectedCombos.forEach { combo ->
                                InputChip(
                                    selected = true,
                                    onClick = { selectedCombos.remove(combo) },
                                    label = {
                                        Text(
                                            text = combo,
                                            fontFamily = FontFamily.Monospace,
                                            fontWeight = FontWeight.SemiBold,
                                        )
                                    },
                                    trailingIcon = {
                                        Icon(
                                            Icons.Rounded.Close,
                                            contentDescription = "移除",
                                            modifier = Modifier.size(16.dp),
                                        )
                                    },
                                )
                            }
                        }
                    }
                }
            }

            // 2. Live physical keyboard capture box
            Surface(
                modifier = Modifier
                    .fillMaxWidth()
                    .focusRequester(captureFocus)
                    .focusable()
                    .onPreviewKeyEvent { ev ->
                        if (!recording || ev.type != KeyEventType.KeyDown) {
                            return@onPreviewKeyEvent false
                        }
                        val token = androidKeyCodeToToken(ev.nativeKeyEvent.keyCode) ?: return@onPreviewKeyEvent true
                        val parts = mutableListOf<String>()
                        if (ev.isCtrlPressed && token != "Ctrl") parts.add("Ctrl")
                        if (ev.isAltPressed && token != "Alt") parts.add("Alt")
                        if (ev.isShiftPressed && token != "Shift") parts.add("Shift")
                        if (ev.isMetaPressed && token != "Win") parts.add("Win")
                        parts.add(token)
                        addCombo(parts.joinToString("+"))
                        recording = false
                        true
                    }
                    .clickable { recording = !recording },
                shape = RoundedCornerShape(20.dp),
                color = if (recording) {
                    MaterialTheme.colorScheme.primaryContainer
                } else {
                    MaterialTheme.colorScheme.surfaceBright
                },
                border = if (recording) {
                    BorderStroke(1.5.dp, MaterialTheme.colorScheme.primary)
                } else {
                    null
                },
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 14.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    IconTile(
                        icon = Icons.Rounded.Keyboard,
                        contentDescription = null,
                        containerColor = if (recording) {
                            MaterialTheme.colorScheme.primary
                        } else {
                            MaterialTheme.colorScheme.secondaryContainer.copy(alpha = 0.7f)
                        },
                        iconTint = if (recording) {
                            MaterialTheme.colorScheme.onPrimary
                        } else {
                            MaterialTheme.colorScheme.onSecondaryContainer
                        },
                    )
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = if (recording) "正在等待按键… 请直接按电脑键盘" else "按键录制（点此激活）",
                            style = MaterialTheme.typography.titleSmall,
                            fontWeight = FontWeight.SemiBold,
                        )
                        Text(
                            text = if (recording) "支持单键（如 Alt / F1）或组合键（如 Alt+Left）" else "在 mstsc 中直接按一下物理键盘即可自动填入",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
            }

            // 3. One-tap recommended presets
            Surface(
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(20.dp),
                color = MaterialTheme.colorScheme.surfaceBright,
            ) {
                Column(
                    modifier = Modifier.padding(14.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text(
                        text = "常用推荐（点击切换）",
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    FlowRow(
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        request.presets.forEach { preset ->
                            val active = selectedCombos.any { it.equals(preset, ignoreCase = true) }
                            FilterChip(
                                selected = active,
                                onClick = {
                                    if (active) {
                                        selectedCombos.removeAll { it.equals(preset, ignoreCase = true) }
                                    } else {
                                        addCombo(preset)
                                    }
                                },
                                label = { Text(preset, fontFamily = FontFamily.Monospace) },
                            )
                        }
                    }
                }
            }

            // 4. Visual modifier + key composer (no typing!)
            Surface(
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(20.dp),
                color = MaterialTheme.colorScheme.surfaceBright,
            ) {
                Column(
                    modifier = Modifier.padding(14.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    Text(
                        text = "自定义组合键（勾选修饰键 + 主键）",
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        FilterChip(selected = modCtrl, onClick = { modCtrl = !modCtrl }, label = { Text("Ctrl") })
                        FilterChip(selected = modAlt, onClick = { modAlt = !modAlt }, label = { Text("Alt") })
                        FilterChip(selected = modShift, onClick = { modShift = !modShift }, label = { Text("Shift") })
                        FilterChip(selected = modWin, onClick = { modWin = !modWin }, label = { Text("Win") })
                    }
                    HorizontalDivider(thickness = 0.75.dp, color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.4f))
                    FlowRow(
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                        verticalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        triggerOptions.forEach { key ->
                            FilterChip(
                                selected = pickedTrigger == key,
                                onClick = { pickedTrigger = key },
                                label = { Text(key, fontFamily = FontFamily.Monospace) },
                            )
                        }
                    }
                    OutlinedButton(
                        onClick = { addCombo(buildManualCombo()) },
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Icon(Icons.Rounded.Add, null, modifier = Modifier.size(18.dp))
                        Text("添加 ${buildManualCombo()}", modifier = Modifier.padding(start = 6.dp))
                    }
                }
            }

            Spacer(modifier = Modifier.height(2.dp))

            Button(
                onClick = {
                    val spec = if (selectedCombos.isEmpty()) "none" else selectedCombos.joinToString("|")
                    request.onConfirm(spec)
                    onDismiss()
                },
                modifier = Modifier.fillMaxWidth(),
            ) {
                Text("保存并热重载")
            }
        }
    }
}

private fun androidKeyCodeToToken(keyCode: Int): String? = when (keyCode) {
    KeyEvent.KEYCODE_ESCAPE -> "Esc"
    KeyEvent.KEYCODE_ALT_LEFT, KeyEvent.KEYCODE_ALT_RIGHT -> "Alt"
    KeyEvent.KEYCODE_CTRL_LEFT, KeyEvent.KEYCODE_CTRL_RIGHT -> "Ctrl"
    KeyEvent.KEYCODE_SHIFT_LEFT, KeyEvent.KEYCODE_SHIFT_RIGHT -> "Shift"
    KeyEvent.KEYCODE_META_LEFT, KeyEvent.KEYCODE_META_RIGHT -> "Win"
    KeyEvent.KEYCODE_MENU -> "Menu"
    KeyEvent.KEYCODE_TAB -> "Tab"
    KeyEvent.KEYCODE_SPACE -> "Space"
    KeyEvent.KEYCODE_ENTER -> "Enter"
    KeyEvent.KEYCODE_DEL -> "Backspace"
    KeyEvent.KEYCODE_FORWARD_DEL -> "Delete"
    KeyEvent.KEYCODE_MOVE_HOME -> "Home"
    KeyEvent.KEYCODE_MOVE_END -> "End"
    KeyEvent.KEYCODE_PAGE_UP -> "PageUp"
    KeyEvent.KEYCODE_PAGE_DOWN -> "PageDown"
    KeyEvent.KEYCODE_DPAD_UP -> "Up"
    KeyEvent.KEYCODE_DPAD_DOWN -> "Down"
    KeyEvent.KEYCODE_DPAD_LEFT -> "Left"
    KeyEvent.KEYCODE_DPAD_RIGHT -> "Right"
    in KeyEvent.KEYCODE_F1..KeyEvent.KEYCODE_F12 -> "F${keyCode - KeyEvent.KEYCODE_F1 + 1}"
    in KeyEvent.KEYCODE_A..KeyEvent.KEYCODE_Z -> ('A' + (keyCode - KeyEvent.KEYCODE_A)).toString()
    in KeyEvent.KEYCODE_0..KeyEvent.KEYCODE_9 -> ('0' + (keyCode - KeyEvent.KEYCODE_0)).toString()
    else -> null
}
