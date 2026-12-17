/// Maps RDP PC XT Set 1 scancodes (`(code, extended)`) to Android `KeyEvent.KEYCODE_*` constants.
pub fn scancode_to_android_keycode(code: u8, extended: bool) -> Option<i32> {
    if extended {
        return match code {
            0x1C => Some(160),      // KEYCODE_NUMPAD_ENTER
            0x1D => Some(114),      // KEYCODE_CTRL_RIGHT
            0x35 => Some(154),      // KEYCODE_NUMPAD_DIVIDE
            0x38 => Some(58),       // KEYCODE_ALT_RIGHT
            0x47 => Some(122),      // KEYCODE_MOVE_HOME
            0x48 => Some(19),       // KEYCODE_DPAD_UP
            0x49 => Some(92),       // KEYCODE_PAGE_UP
            0x4B => Some(21),       // KEYCODE_DPAD_LEFT
            0x4D => Some(22),       // KEYCODE_DPAD_RIGHT
            0x4F => Some(123),      // KEYCODE_MOVE_END
            0x50 => Some(20),       // KEYCODE_DPAD_DOWN
            0x51 => Some(93),       // KEYCODE_PAGE_DOWN
            0x52 => Some(124),      // KEYCODE_INSERT
            0x53 => Some(112),      // KEYCODE_FORWARD_DEL
            0x5B | 0x5C => Some(3), // Left/Right Windows key -> KEYCODE_HOME
            0x5D => Some(187),      // Menu/App key -> KEYCODE_APP_SWITCH (Recents)
            _ => None,
        };
    }

    match code {
        0x01 => Some(4),   // Esc -> KEYCODE_BACK (Android Back navigation)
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

/// Checks whether the incoming key-down completes the default rotation shortcut `Ctrl+Alt+Shift+R`.
pub fn is_rotation_hotkey(
    code: u8,
    extended: bool,
    ctrl_held: bool,
    alt_held: bool,
    shift_held: bool,
) -> bool {
    !extended && code == 0x13 && ctrl_held && alt_held && shift_held
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_navigation_and_alphanumeric_keys() {
        assert_eq!(scancode_to_android_keycode(0x01, false), Some(4)); // Esc -> BACK
        assert_eq!(scancode_to_android_keycode(0x5B, true), Some(3)); // Win -> HOME
        assert_eq!(scancode_to_android_keycode(0x5D, true), Some(187)); // Menu -> RECENTS
        assert_eq!(scancode_to_android_keycode(0x1E, false), Some(29)); // A
        assert!(is_rotation_hotkey(0x13, false, true, true, true));
        assert!(!is_rotation_hotkey(0x13, false, true, false, true));
    }
}
