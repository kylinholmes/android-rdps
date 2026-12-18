pub const ANDROID_KEYCODE_HOME: i32 = 3;
pub const ANDROID_KEYCODE_BACK: i32 = 4;
pub const ANDROID_KEYCODE_APP_SWITCH: i32 = 187;

/// Maps raw RDP PC XT Set 1 scancodes (`(code, extended)`) to Android `KeyEvent.KEYCODE_*` constants.
///
/// Note: System navigation shortcuts ("三大金刚" Back / Home / Recents) are matched first via
/// [`ShortcutBindings`] before falling back to this raw scancode table, so rebinding `shortcut_back`
/// away from `"Esc"` lets `Esc` (`0x01`) act as genuine `KEYCODE_ESCAPE (111)` in terminal/editor apps.
pub fn scancode_to_android_keycode(code: u8, extended: bool) -> Option<i32> {
    if extended {
        return match code {
            0x1C => Some(160), // KEYCODE_NUMPAD_ENTER
            0x1D => Some(114), // KEYCODE_CTRL_RIGHT
            0x35 => Some(154), // KEYCODE_NUMPAD_DIVIDE
            0x38 => Some(58),  // KEYCODE_ALT_RIGHT
            0x47 => Some(122), // KEYCODE_MOVE_HOME
            0x48 => Some(19),  // KEYCODE_DPAD_UP
            0x49 => Some(92),  // KEYCODE_PAGE_UP
            0x4B => Some(21),  // KEYCODE_DPAD_LEFT
            0x4D => Some(22),  // KEYCODE_DPAD_RIGHT
            0x4F => Some(123), // KEYCODE_MOVE_END
            0x50 => Some(20),  // KEYCODE_DPAD_DOWN
            0x51 => Some(93),  // KEYCODE_PAGE_DOWN
            0x52 => Some(124), // KEYCODE_INSERT
            0x53 => Some(112), // KEYCODE_FORWARD_DEL
            0x5B => Some(117), // KEYCODE_META_LEFT
            0x5C => Some(118), // KEYCODE_META_RIGHT
            0x5D => Some(82),  // KEYCODE_MENU
            _ => None,
        };
    }

    match code {
        0x01 => Some(111), // Esc -> KEYCODE_ESCAPE (intercepted as BACK when shortcut_back = "Esc")
        0x02 => Some(8),   // '1' -> KEYCODE_1
        0x03 => Some(9),   // '2'
        0x04 => Some(10),  // '3'
        0x05 => Some(11),  // '4'
        0x06 => Some(12),  // '5'
        0x07 => Some(13),  // '6'
        0x08 => Some(14),  // '7'
        0x09 => Some(15),  // '8'
        0x0A => Some(16),  // '9'
        0x0B => Some(7),   // '0' -> KEYCODE_0
        0x0C => Some(69),  // '-' -> KEYCODE_MINUS
        0x0D => Some(70),  // '=' -> KEYCODE_EQUALS
        0x0E => Some(67),  // Backspace -> KEYCODE_DEL
        0x0F => Some(61),  // Tab -> KEYCODE_TAB
        0x10 => Some(45),  // Q
        0x11 => Some(51),  // W
        0x12 => Some(33),  // E
        0x13 => Some(46),  // R
        0x14 => Some(48),  // T
        0x15 => Some(53),  // Y
        0x16 => Some(49),  // U
        0x17 => Some(37),  // I
        0x18 => Some(43),  // O
        0x19 => Some(44),  // P
        0x1A => Some(71),  // '['
        0x1B => Some(72),  // ']'
        0x1C => Some(66),  // Enter -> KEYCODE_ENTER
        0x1D => Some(113), // Left Ctrl -> KEYCODE_CTRL_LEFT
        0x1E => Some(29),  // A
        0x1F => Some(47),  // S
        0x20 => Some(32),  // D
        0x21 => Some(34),  // F
        0x22 => Some(35),  // G
        0x23 => Some(36),  // H
        0x24 => Some(38),  // J
        0x25 => Some(39),  // K
        0x26 => Some(40),  // L
        0x27 => Some(74),  // ';'
        0x28 => Some(75),  // '\''
        0x29 => Some(68),  // '`' -> KEYCODE_GRAVE
        0x2A => Some(59),  // Left Shift -> KEYCODE_SHIFT_LEFT
        0x2B => Some(73),  // '\\' -> KEYCODE_BACKSLASH
        0x2C => Some(54),  // Z
        0x2D => Some(52),  // X
        0x2E => Some(31),  // C
        0x2F => Some(50),  // V
        0x30 => Some(30),  // B
        0x31 => Some(42),  // N
        0x32 => Some(41),  // M
        0x33 => Some(55),  // ','
        0x34 => Some(56),  // '.'
        0x35 => Some(76),  // '/'
        0x36 => Some(60),  // Right Shift -> KEYCODE_SHIFT_RIGHT
        0x37 => Some(155), // Numpad *
        0x38 => Some(57),  // Left Alt -> KEYCODE_ALT_LEFT
        0x39 => Some(62),  // Space -> KEYCODE_SPACE
        0x3A => Some(115), // CapsLock -> KEYCODE_CAPS_LOCK
        0x3B => Some(131), // F1
        0x3C => Some(132), // F2
        0x3D => Some(133), // F3
        0x3E => Some(134), // F4
        0x3F => Some(135), // F5
        0x40 => Some(136), // F6
        0x41 => Some(137), // F7
        0x42 => Some(138), // F8
        0x43 => Some(139), // F9
        0x44 => Some(140), // F10
        0x57 => Some(141), // F11
        0x58 => Some(142), // F12
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModifierState {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TriggerKey {
    Exact { code: u8, extended: bool },
    AnyWin,
    AnyAlt,
    AnyCtrl,
    AnyShift,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HotkeyBinding {
    ctrl: bool,
    alt: bool,
    shift: bool,
    win: bool,
    trigger: TriggerKey,
}

impl HotkeyBinding {
    pub fn parse(raw: &str) -> Result<Self, String> {
        let mut ctrl = false;
        let mut alt = false;
        let mut shift = false;
        let mut win = false;
        let mut trigger: Option<TriggerKey> = None;

        let parts: Vec<&str> = raw
            .split('+')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if parts.is_empty() {
            return Err("empty hotkey specification".to_string());
        }

        for (idx, token) in parts.iter().enumerate() {
            let is_last = idx + 1 == parts.len();
            let lower = token.to_ascii_lowercase();

            if !is_last {
                match lower.as_str() {
                    "ctrl" | "control" | "ctl" => ctrl = true,
                    "alt" | "option" => alt = true,
                    "shift" => shift = true,
                    "win" | "super" | "meta" | "cmd" => win = true,
                    other => {
                        return Err(format!(
                            "unknown modifier '{other}' in shortcut '{raw}' (expected Ctrl, Alt, Shift, Win)"
                        ));
                    }
                }
            } else {
                trigger = Some(parse_trigger_token(&lower)?);
            }
        }

        Ok(Self {
            ctrl,
            alt,
            shift,
            win,
            trigger: trigger.ok_or_else(|| format!("missing trigger key in '{raw}'"))?,
        })
    }

    pub fn matches(&self, code: u8, extended: bool, mods: ModifierState) -> bool {
        match self.trigger {
            TriggerKey::AnyWin => {
                let is_win_key = extended && (code == 0x5B || code == 0x5C);
                is_win_key
                    && self.ctrl == mods.ctrl
                    && self.alt == mods.alt
                    && self.shift == mods.shift
            }
            TriggerKey::AnyAlt => {
                let is_alt_key = code == 0x38;
                is_alt_key
                    && self.ctrl == mods.ctrl
                    && self.shift == mods.shift
                    && self.win == mods.win
            }
            TriggerKey::AnyCtrl => {
                let is_ctrl_key = code == 0x1D;
                is_ctrl_key
                    && self.alt == mods.alt
                    && self.shift == mods.shift
                    && self.win == mods.win
            }
            TriggerKey::AnyShift => {
                let is_shift_key = !extended && (code == 0x2A || code == 0x36);
                is_shift_key
                    && self.ctrl == mods.ctrl
                    && self.alt == mods.alt
                    && self.win == mods.win
            }
            TriggerKey::Exact {
                code: exp_code,
                extended: exp_ext,
            } => {
                let win_ok = if exp_ext && (exp_code == 0x5B || exp_code == 0x5C) {
                    true
                } else {
                    self.win == mods.win
                };
                let alt_ok = if exp_code == 0x38 {
                    true
                } else {
                    self.alt == mods.alt
                };
                let ctrl_ok = if exp_code == 0x1D {
                    true
                } else {
                    self.ctrl == mods.ctrl
                };
                let shift_ok = if !exp_ext && (exp_code == 0x2A || exp_code == 0x36) {
                    true
                } else {
                    self.shift == mods.shift
                };
                code == exp_code && extended == exp_ext && ctrl_ok && alt_ok && shift_ok && win_ok
            }
        }
    }
}

/// One or more `|` / `,`-separated hotkey bindings (or empty when set to `""` / `"none"` / `"disabled"`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HotkeySet {
    bindings: Vec<HotkeyBinding>,
}

impl HotkeySet {
    pub fn parse(spec: &str) -> Result<Self, String> {
        let trimmed = spec.trim();
        if trimmed.is_empty()
            || trimmed.eq_ignore_ascii_case("none")
            || trimmed.eq_ignore_ascii_case("disabled")
            || trimmed.eq_ignore_ascii_case("off")
        {
            return Ok(Self {
                bindings: Vec::new(),
            });
        }

        let mut bindings = Vec::new();
        for part in trimmed.split(['|', ',']) {
            let sub = part.trim();
            if sub.is_empty() {
                continue;
            }
            bindings.push(HotkeyBinding::parse(sub)?);
        }
        Ok(Self { bindings })
    }

    pub fn matches(&self, code: u8, extended: bool, mods: ModifierState) -> bool {
        self.bindings
            .iter()
            .any(|b| b.matches(code, extended, mods))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InterceptedShortcut {
    NavigateKey(i32),
    RotateScreen,
}

/// Runtime shortcut table for Android's "三大金刚" (Back / Home / Recents) and seamless rotation.
#[derive(Debug, Clone)]
pub struct ShortcutBindings {
    pub back: HotkeySet,
    pub home: HotkeySet,
    pub recents: HotkeySet,
    pub rotate: HotkeySet,
}

impl Default for ShortcutBindings {
    fn default() -> Self {
        Self {
            back: HotkeySet::parse("Esc|Alt+Left|F1").unwrap(),
            home: HotkeySet::parse("Win|Ctrl+Alt+H|Alt+Home|F2").unwrap(),
            recents: HotkeySet::parse("Menu|Ctrl+Alt+Tab|Alt+Up|F3").unwrap(),
            rotate: HotkeySet::parse("Ctrl+Alt+Shift+R|F4").unwrap(),
        }
    }
}

impl ShortcutBindings {
    pub fn from_specs(
        back_spec: &str,
        home_spec: &str,
        recents_spec: &str,
        rotate_spec: &str,
    ) -> Result<Self, String> {
        Ok(Self {
            back: HotkeySet::parse(back_spec)
                .map_err(|e| format!("invalid shortcut_back '{back_spec}': {e}"))?,
            home: HotkeySet::parse(home_spec)
                .map_err(|e| format!("invalid shortcut_home '{home_spec}': {e}"))?,
            recents: HotkeySet::parse(recents_spec)
                .map_err(|e| format!("invalid shortcut_recents '{recents_spec}': {e}"))?,
            rotate: HotkeySet::parse(rotate_spec)
                .map_err(|e| format!("invalid rotation_shortcut '{rotate_spec}': {e}"))?,
        })
    }

    pub fn match_keydown(
        &self,
        code: u8,
        extended: bool,
        mods: ModifierState,
    ) -> Option<InterceptedShortcut> {
        if self.rotate.matches(code, extended, mods) {
            return Some(InterceptedShortcut::RotateScreen);
        }
        if self.back.matches(code, extended, mods) {
            return Some(InterceptedShortcut::NavigateKey(ANDROID_KEYCODE_BACK));
        }
        if self.home.matches(code, extended, mods) {
            return Some(InterceptedShortcut::NavigateKey(ANDROID_KEYCODE_HOME));
        }
        if self.recents.matches(code, extended, mods) {
            return Some(InterceptedShortcut::NavigateKey(ANDROID_KEYCODE_APP_SWITCH));
        }
        None
    }
}

/// Legacy helper checking the default rotation shortcut `Ctrl+Alt+Shift+R`.
pub fn is_rotation_hotkey(
    code: u8,
    extended: bool,
    ctrl_held: bool,
    alt_held: bool,
    shift_held: bool,
) -> bool {
    !extended && code == 0x13 && ctrl_held && alt_held && shift_held
}

fn parse_trigger_token(lower: &str) -> Result<TriggerKey, String> {
    let exact = |code: u8, extended: bool| Ok(TriggerKey::Exact { code, extended });
    match lower {
        "win" | "super" | "meta" | "cmd" => Ok(TriggerKey::AnyWin),
        "lwin" => exact(0x5B, true),
        "rwin" => exact(0x5C, true),
        "alt" | "option" => Ok(TriggerKey::AnyAlt),
        "lalt" => exact(0x38, false),
        "ralt" => exact(0x38, true),
        "ctrl" | "control" | "ctl" => Ok(TriggerKey::AnyCtrl),
        "lctrl" => exact(0x1D, false),
        "rctrl" => exact(0x1D, true),
        "shift" => Ok(TriggerKey::AnyShift),
        "lshift" => exact(0x2A, false),
        "rshift" => exact(0x36, false),
        "menu" | "apps" | "app" => exact(0x5D, true),
        "esc" | "escape" => exact(0x01, false),
        "tab" => exact(0x0F, false),
        "enter" | "return" => exact(0x1C, false),
        "space" => exact(0x39, false),
        "backspace" | "bksp" => exact(0x0E, false),
        "del" | "delete" => exact(0x53, true),
        "ins" | "insert" => exact(0x52, true),
        "home" => exact(0x47, true),
        "end" => exact(0x4F, true),
        "pgup" | "pageup" => exact(0x49, true),
        "pgdn" | "pagedown" => exact(0x51, true),
        "up" => exact(0x48, true),
        "down" => exact(0x50, true),
        "left" => exact(0x4B, true),
        "right" => exact(0x4D, true),
        "f1" => exact(0x3B, false),
        "f2" => exact(0x3C, false),
        "f3" => exact(0x3D, false),
        "f4" => exact(0x3E, false),
        "f5" => exact(0x3F, false),
        "f6" => exact(0x40, false),
        "f7" => exact(0x41, false),
        "f8" => exact(0x42, false),
        "f9" => exact(0x43, false),
        "f10" => exact(0x44, false),
        "f11" => exact(0x57, false),
        "f12" => exact(0x58, false),
        "-" | "minus" => exact(0x0C, false),
        "=" | "equals" => exact(0x0D, false),
        "[" => exact(0x1A, false),
        "]" => exact(0x1B, false),
        "\\" | "backslash" => exact(0x2B, false),
        ";" | "semicolon" => exact(0x27, false),
        "'" | "quote" => exact(0x28, false),
        "`" | "grave" | "backtick" => exact(0x29, false),
        "," | "comma" => exact(0x33, false),
        "." | "period" => exact(0x34, false),
        "/" | "slash" => exact(0x35, false),
        "0" => exact(0x0B, false),
        "1" => exact(0x02, false),
        "2" => exact(0x03, false),
        "3" => exact(0x04, false),
        "4" => exact(0x05, false),
        "5" => exact(0x06, false),
        "6" => exact(0x07, false),
        "7" => exact(0x08, false),
        "8" => exact(0x09, false),
        "9" => exact(0x0A, false),
        "a" => exact(0x1E, false),
        "b" => exact(0x30, false),
        "c" => exact(0x2E, false),
        "d" => exact(0x20, false),
        "e" => exact(0x12, false),
        "f" => exact(0x21, false),
        "g" => exact(0x22, false),
        "h" => exact(0x23, false),
        "i" => exact(0x17, false),
        "j" => exact(0x24, false),
        "k" => exact(0x25, false),
        "l" => exact(0x26, false),
        "m" => exact(0x32, false),
        "n" => exact(0x31, false),
        "o" => exact(0x18, false),
        "p" => exact(0x19, false),
        "q" => exact(0x10, false),
        "r" => exact(0x13, false),
        "s" => exact(0x1F, false),
        "t" => exact(0x14, false),
        "u" => exact(0x16, false),
        "v" => exact(0x2F, false),
        "w" => exact(0x11, false),
        "x" => exact(0x2D, false),
        "y" => exact(0x15, false),
        "z" => exact(0x2C, false),
        other => Err(format!("unsupported key token '{other}'")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_three_navigation_shortcuts_and_custom_rebindings() {
        let defaults = ShortcutBindings::default();
        let no_mods = ModifierState {
            ctrl: false,
            alt: false,
            shift: false,
            win: false,
        };

        // Default Esc -> BACK, Win -> HOME, Menu or Ctrl+Alt+Tab -> RECENTS
        assert_eq!(
            defaults.match_keydown(0x01, false, no_mods),
            Some(InterceptedShortcut::NavigateKey(ANDROID_KEYCODE_BACK))
        );
        assert_eq!(
            defaults.match_keydown(
                0x5B,
                true,
                ModifierState {
                    win: true,
                    ..no_mods
                }
            ),
            Some(InterceptedShortcut::NavigateKey(ANDROID_KEYCODE_HOME))
        );
        assert_eq!(
            defaults.match_keydown(
                0x0F,
                false,
                ModifierState {
                    ctrl: true,
                    alt: true,
                    shift: false,
                    win: false
                }
            ),
            Some(InterceptedShortcut::NavigateKey(ANDROID_KEYCODE_APP_SWITCH))
        );

        // Rebind Back to Alt+Left, Home to F1, Recents to F2; raw Esc now passes through!
        let custom =
            ShortcutBindings::from_specs("Alt+Left", "F1", "F2", "Ctrl+Alt+Shift+R").unwrap();
        assert_eq!(custom.match_keydown(0x01, false, no_mods), None);
        assert_eq!(scancode_to_android_keycode(0x01, false), Some(111)); // KEYCODE_ESCAPE
        assert_eq!(
            custom.match_keydown(
                0x4B,
                true,
                ModifierState {
                    alt: true,
                    ..no_mods
                }
            ),
            Some(InterceptedShortcut::NavigateKey(ANDROID_KEYCODE_BACK))
        );
        assert_eq!(
            custom.match_keydown(0x3B, false, no_mods),
            Some(InterceptedShortcut::NavigateKey(ANDROID_KEYCODE_HOME))
        );
        assert_eq!(
            custom.match_keydown(0x3C, false, no_mods),
            Some(InterceptedShortcut::NavigateKey(ANDROID_KEYCODE_APP_SWITCH))
        );
    }

    #[test]
    fn supports_none_and_rejects_bad_hotkey_syntax() {
        let disabled = HotkeySet::parse("none").unwrap();
        assert!(!disabled.matches(
            0x01,
            false,
            ModifierState {
                ctrl: false,
                alt: false,
                shift: false,
                win: false
            }
        ));
        assert!(HotkeySet::parse("Hyper+FooKey").is_err());

        // Standalone modifier triggers such as "Alt" must parse and match cleanly.
        let alt_back = ShortcutBindings::from_specs("Alt", "Win", "Menu", "F4").unwrap();
        assert_eq!(
            alt_back.match_keydown(
                0x38,
                false,
                ModifierState {
                    ctrl: false,
                    alt: true,
                    shift: false,
                    win: false,
                }
            ),
            Some(InterceptedShortcut::NavigateKey(ANDROID_KEYCODE_BACK))
        );
    }
}
