//! Linux `/dev/uinput` fallback input backend for ROMs that block
//! `InputManager.injectInputEvent`.

use std::io;

#[cfg(any(target_os = "linux", target_os = "android"))]
mod imp {
    use std::ffi::CString;
    use std::io;

    const UI_DEV_CREATE: libc::c_ulong = 0x5501;
    const UI_DEV_DESTROY: libc::c_ulong = 0x5502;
    const UI_SET_EVBIT: libc::c_ulong = 0x4004_5564;
    const UI_SET_KEYBIT: libc::c_ulong = 0x4004_5565;
    const UI_SET_RELBIT: libc::c_ulong = 0x4004_5566;
    const UI_SET_ABSBIT: libc::c_ulong = 0x4004_5567;
    const UI_SET_PROPBIT: libc::c_ulong = 0x4004_556e;

    const EV_SYN: u16 = 0x00;
    const EV_KEY: u16 = 0x01;
    const EV_REL: u16 = 0x02;
    const EV_ABS: u16 = 0x03;

    const SYN_REPORT: u16 = 0x00;
    const REL_HWHEEL: u16 = 0x06;
    const REL_WHEEL: u16 = 0x08;
    const ABS_X: u16 = 0x00;
    const ABS_Y: u16 = 0x01;
    const ABS_MT_POSITION_X: u16 = 0x35;
    const ABS_MT_POSITION_Y: u16 = 0x36;
    const ABS_MT_TRACKING_ID: u16 = 0x39;

    const BTN_TOUCH: i32 = 0x14a;
    const INPUT_PROP_DIRECT: libc::c_int = 0x01;
    const UINPUT_MAX_NAME_SIZE: usize = 80;

    #[repr(C)]
    struct InputId {
        bustype: u16,
        vendor: u16,
        product: u16,
        version: u16,
    }

    #[repr(C)]
    struct UinputUserDev {
        name: [u8; UINPUT_MAX_NAME_SIZE],
        id: InputId,
        ff_effects_max: u32,
        absmax: [i32; 64],
        absmin: [i32; 64],
        absfuzz: [i32; 64],
        absflat: [i32; 64],
    }

    #[repr(C)]
    struct InputEvent {
        tv_sec: libc::time_t,
        tv_usec: libc::suseconds_t,
        type_: u16,
        code: u16,
        value: i32,
    }

    /// Virtual `/dev/uinput` touchscreen + keyboard + scroll device.
    pub struct UinputDevice {
        fd: libc::c_int,
        max_x: i32,
        max_y: i32,
    }

    impl UinputDevice {
        pub fn open(width: u32, height: u32) -> io::Result<Self> {
            let max_x = (width.max(1) - 1) as i32;
            let max_y = (height.max(1) - 1) as i32;
            let c_path = CString::new("/dev/uinput").unwrap();
            // SAFETY: Standard character device open; checked immediately below.
            let fd = unsafe { libc::open(c_path.as_ptr(), libc::O_WRONLY | libc::O_NONBLOCK) };
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }

            let init = (|| -> io::Result<()> {
                // SAFETY: Valid uinput ioctls on open fd.
                unsafe {
                    for ev in [EV_SYN as i32, EV_KEY as i32, EV_ABS as i32, EV_REL as i32] {
                        if libc::ioctl(fd, UI_SET_EVBIT as _, ev) < 0 {
                            return Err(io::Error::last_os_error());
                        }
                    }
                    if libc::ioctl(fd, UI_SET_PROPBIT as _, INPUT_PROP_DIRECT) < 0 {
                        return Err(io::Error::last_os_error());
                    }
                    for abs in [
                        ABS_X as i32,
                        ABS_Y as i32,
                        ABS_MT_POSITION_X as i32,
                        ABS_MT_POSITION_Y as i32,
                        ABS_MT_TRACKING_ID as i32,
                    ] {
                        if libc::ioctl(fd, UI_SET_ABSBIT as _, abs) < 0 {
                            return Err(io::Error::last_os_error());
                        }
                    }
                    for rel in [REL_WHEEL as i32, REL_HWHEEL as i32] {
                        if libc::ioctl(fd, UI_SET_RELBIT as _, rel) < 0 {
                            return Err(io::Error::last_os_error());
                        }
                    }
                    if libc::ioctl(fd, UI_SET_KEYBIT as _, BTN_TOUCH) < 0 {
                        return Err(io::Error::last_os_error());
                    }
                    // Register standard Linux keycodes (1..=248) so navigation & text keys work.
                    for k in 1..=248 {
                        let _ = libc::ioctl(fd, UI_SET_KEYBIT as _, k as libc::c_int);
                    }
                }

                let mut udev = UinputUserDev {
                    name: [0u8; UINPUT_MAX_NAME_SIZE],
                    id: InputId {
                        bustype: 0x03,
                        vendor: 0x18d1,
                        product: 0x4ee8,
                        version: 1,
                    },
                    ff_effects_max: 0,
                    absmax: [0; 64],
                    absmin: [0; 64],
                    absfuzz: [0; 64],
                    absflat: [0; 64],
                };
                let name = b"rdpsd-uinput-virtual";
                udev.name[..name.len()].copy_from_slice(name);
                udev.absmax[ABS_X as usize] = max_x;
                udev.absmax[ABS_Y as usize] = max_y;
                udev.absmax[ABS_MT_POSITION_X as usize] = max_x;
                udev.absmax[ABS_MT_POSITION_Y as usize] = max_y;
                udev.absmax[ABS_MT_TRACKING_ID as usize] = 65535;

                let sz = std::mem::size_of::<UinputUserDev>();
                // SAFETY: Stack-allocated `#[repr(C)]` struct of exact `sz`.
                let written = unsafe {
                    libc::write(
                        fd,
                        (&udev as *const UinputUserDev).cast::<libc::c_void>(),
                        sz,
                    )
                };
                if written != sz as isize {
                    return Err(io::Error::last_os_error());
                }
                // SAFETY: Creating virtual uinput device after writing device descriptor.
                if unsafe { libc::ioctl(fd, UI_DEV_CREATE as _) } < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            })();

            if let Err(err) = init {
                // SAFETY: Closing failed fd once.
                unsafe {
                    let _ = libc::close(fd);
                }
                return Err(err);
            }

            Ok(Self { fd, max_x, max_y })
        }

        fn emit(&self, type_: u16, code: u16, value: i32) {
            let ev = InputEvent {
                tv_sec: 0,
                tv_usec: 0,
                type_,
                code,
                value,
            };
            let sz = std::mem::size_of::<InputEvent>();
            // SAFETY: Stack-allocated `#[repr(C)]` InputEvent written to valid uinput fd.
            unsafe {
                let _ = libc::write(
                    self.fd,
                    (&ev as *const InputEvent).cast::<libc::c_void>(),
                    sz,
                );
            }
        }

        pub fn touch_down(&self, x: i32, y: i32) {
            let cx = x.clamp(0, self.max_x);
            let cy = y.clamp(0, self.max_y);
            self.emit(EV_ABS, ABS_MT_TRACKING_ID, 0);
            self.emit(EV_ABS, ABS_MT_POSITION_X, cx);
            self.emit(EV_ABS, ABS_MT_POSITION_Y, cy);
            self.emit(EV_ABS, ABS_X, cx);
            self.emit(EV_ABS, ABS_Y, cy);
            self.emit(EV_KEY, BTN_TOUCH as u16, 1);
            self.emit(EV_SYN, SYN_REPORT, 0);
        }

        pub fn touch_move(&self, x: i32, y: i32) {
            let cx = x.clamp(0, self.max_x);
            let cy = y.clamp(0, self.max_y);
            self.emit(EV_ABS, ABS_MT_POSITION_X, cx);
            self.emit(EV_ABS, ABS_MT_POSITION_Y, cy);
            self.emit(EV_ABS, ABS_X, cx);
            self.emit(EV_ABS, ABS_Y, cy);
            self.emit(EV_SYN, SYN_REPORT, 0);
        }

        pub fn touch_up(&self) {
            self.emit(EV_ABS, ABS_MT_TRACKING_ID, -1);
            self.emit(EV_KEY, BTN_TOUCH as u16, 0);
            self.emit(EV_SYN, SYN_REPORT, 0);
        }

        pub fn scroll(&self, vscroll: i32, hscroll: i32) {
            let vw = vscroll / 120;
            let hw = hscroll / 120;
            if vw != 0 {
                self.emit(EV_REL, REL_WHEEL, vw);
            }
            if hw != 0 {
                self.emit(EV_REL, REL_HWHEEL, hw);
            }
            if vw != 0 || hw != 0 {
                self.emit(EV_SYN, SYN_REPORT, 0);
            }
        }

        pub fn key_android(&self, android_keycode: i32, down: bool) {
            if let Some(linux_key) = super::android_keycode_to_linux_key(android_keycode) {
                self.emit(EV_KEY, linux_key, if down { 1 } else { 0 });
                self.emit(EV_SYN, SYN_REPORT, 0);
            }
        }
    }

    impl Drop for UinputDevice {
        fn drop(&mut self) {
            // SAFETY: Destroying and closing owned uinput fd once.
            unsafe {
                let _ = libc::ioctl(self.fd, UI_DEV_DESTROY as _);
                let _ = libc::close(self.fd);
            }
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
mod imp {
    use std::io;

    /// Stub `/dev/uinput` device for non-Linux development hosts.
    pub struct UinputDevice;

    impl UinputDevice {
        pub fn open(_width: u32, _height: u32) -> io::Result<Self> {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "/dev/uinput is only supported on Linux/Android",
            ))
        }
        pub fn touch_down(&self, _x: i32, _y: i32) {}
        pub fn touch_move(&self, _x: i32, _y: i32) {}
        pub fn touch_up(&self) {}
        pub fn scroll(&self, _vscroll: i32, _hscroll: i32) {}
        pub fn key_android(&self, _android_keycode: i32, _down: bool) {}
    }
}

pub use imp::UinputDevice;

/// Maps common Android `KeyEvent.KEYCODE_*` constants to Linux `<linux/input-event-codes.h>` keys.
pub fn android_keycode_to_linux_key(android_keycode: i32) -> Option<u16> {
    match android_keycode {
        3 => Some(172),                               // KEYCODE_HOME -> KEY_HOMEPAGE
        4 => Some(158),                               // KEYCODE_BACK -> KEY_BACK
        7 => Some(11),                                // '0'
        8..=16 => Some((android_keycode - 6) as u16), // '1'..'9' -> 2..=10
        19 => Some(103),                              // DPAD_UP -> KEY_UP
        20 => Some(108),                              // DPAD_DOWN -> KEY_DOWN
        21 => Some(105),                              // DPAD_LEFT -> KEY_LEFT
        22 => Some(106),                              // DPAD_RIGHT -> KEY_RIGHT
        29..=54 => match android_keycode {
            29 => Some(30), // A
            30 => Some(48), // B
            31 => Some(46), // C
            32 => Some(32), // D
            33 => Some(18), // E
            34 => Some(33), // F
            35 => Some(34), // G
            36 => Some(35), // H
            37 => Some(23), // I
            38 => Some(36), // J
            39 => Some(37), // K
            40 => Some(38), // L
            41 => Some(50), // M
            42 => Some(49), // N
            43 => Some(24), // O
            44 => Some(25), // P
            45 => Some(16), // Q
            46 => Some(19), // R
            47 => Some(31), // S
            48 => Some(20), // T
            49 => Some(22), // U
            50 => Some(47), // V
            51 => Some(17), // W
            52 => Some(45), // X
            53 => Some(21), // Y
            54 => Some(44), // Z
            _ => None,
        },
        55 => Some(51),                                           // COMMA
        56 => Some(52),                                           // PERIOD
        57 => Some(56),                                           // ALT_LEFT
        58 => Some(100),                                          // ALT_RIGHT
        59 => Some(42),                                           // SHIFT_LEFT
        60 => Some(54),                                           // SHIFT_RIGHT
        61 => Some(15),                                           // TAB
        62 => Some(57),                                           // SPACE
        66 => Some(28),                                           // ENTER
        67 => Some(14),                                           // DEL (Backspace)
        69 => Some(12),                                           // MINUS
        70 => Some(13),                                           // EQUALS
        76 => Some(53),                                           // SLASH
        82 => Some(139),                                          // MENU
        111 => Some(1),                                           // ESCAPE
        112 => Some(111),                                         // FORWARD_DEL -> KEY_DELETE
        113 => Some(29),                                          // CTRL_LEFT
        114 => Some(97),                                          // CTRL_RIGHT
        131..=140 => Some((59 + (android_keycode - 131)) as u16), // F1..F10
        141 => Some(87),                                          // F11
        142 => Some(88),                                          // F12
        187 => Some(127), // APP_SWITCH -> KEY_COMPOSE / Recents
        _ => None,
    }
}

pub fn probe_uinput_open_error() -> Option<io::Error> {
    UinputDevice::open(1080, 2400).err()
}
