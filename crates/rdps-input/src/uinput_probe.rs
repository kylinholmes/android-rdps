use rdps_common::UinputProbe;

#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn probe_uinput() -> UinputProbe {
    use std::ffi::CString;
    use std::path::Path;

    let path = Path::new("/dev/uinput");
    if !path.exists() {
        return UinputProbe {
            device_exists: false,
            can_create_virtual_device: false,
            detail: "/dev/uinput node not found (CONFIG_INPUT_UINPUT disabled?)".to_string(),
        };
    }

    // Linux uinput ioctl constants (`<linux/uinput.h>`, `_IO('U', ...)` / `_IOW('U', ...)`)
    const UI_DEV_CREATE: libc::c_ulong = 0x5501;
    const UI_DEV_DESTROY: libc::c_ulong = 0x5502;
    const UI_SET_EVBIT: libc::c_ulong = 0x4004_5564;
    const UI_SET_KEYBIT: libc::c_ulong = 0x4004_5565;
    const EV_KEY: libc::c_int = 0x01;
    const KEY_A: libc::c_int = 30;
    const UINPUT_MAX_NAME_SIZE: usize = 80;

    #[repr(C)]
    struct InputId {
        bustype: u16,
        vendor: u16,
        product: u16,
        version: u16,
    }

    // Legacy `uinput_user_dev` write path works universally from Linux 3.x/4.19 through 6.x!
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

    let c_path = CString::new("/dev/uinput").unwrap();
    // SAFETY: Opening character device with standard flags; fd checked for < 0 immediately.
    let fd = unsafe { libc::open(c_path.as_ptr(), libc::O_WRONLY | libc::O_NONBLOCK) };
    if fd < 0 {
        let err = std::io::Error::last_os_error();
        return UinputProbe {
            device_exists: true,
            can_create_virtual_device: false,
            detail: format!("open(/dev/uinput) failed: {err}"),
        };
    }

    let result = (|| -> Result<(), String> {
        // SAFETY: Valid uinput ioctls on open uinput fd.
        unsafe {
            // Note: on Android Bionic vs glibc, ioctl request type is `c_int` on Android and `c_ulong` on glibc.
            if libc::ioctl(fd, UI_SET_EVBIT as _, EV_KEY) < 0 {
                return Err(format!(
                    "ioctl(UI_SET_EVBIT) failed: {}",
                    std::io::Error::last_os_error()
                ));
            }
            if libc::ioctl(fd, UI_SET_KEYBIT as _, KEY_A) < 0 {
                return Err(format!(
                    "ioctl(UI_SET_KEYBIT) failed: {}",
                    std::io::Error::last_os_error()
                ));
            }
        }

        let mut udev = UinputUserDev {
            name: [0u8; UINPUT_MAX_NAME_SIZE],
            id: InputId {
                bustype: 0x03, // BUS_USB
                vendor: 0x18d1,
                product: 0x4ee7,
                version: 1,
            },
            ff_effects_max: 0,
            absmax: [0; 64],
            absmin: [0; 64],
            absfuzz: [0; 64],
            absflat: [0; 64],
        };
        let dev_name = b"rdpsd-uinput-probe";
        udev.name[..dev_name.len()].copy_from_slice(dev_name);

        let size = std::mem::size_of::<UinputUserDev>();
        // SAFETY: Writing stack-allocated `#[repr(C)]` struct of exact `size`.
        let written = unsafe {
            libc::write(
                fd,
                (&udev as *const UinputUserDev).cast::<libc::c_void>(),
                size,
            )
        };
        if written != (size as isize) {
            return Err(format!(
                "write(uinput_user_dev) failed: {}",
                std::io::Error::last_os_error()
            ));
        }

        // SAFETY: Creating and immediately destroying ephemeral probe input device.
        unsafe {
            if libc::ioctl(fd, UI_DEV_CREATE as _) < 0 {
                return Err(format!(
                    "ioctl(UI_DEV_CREATE) failed: {}",
                    std::io::Error::last_os_error()
                ));
            }
            let _ = libc::ioctl(fd, UI_DEV_DESTROY as _);
        }
        Ok(())
    })();

    // SAFETY: Closing valid fd once.
    unsafe {
        let _ = libc::close(fd);
    }

    match result {
        Ok(()) => UinputProbe {
            device_exists: true,
            can_create_virtual_device: true,
            detail: "created and destroyed virtual input device cleanly".to_string(),
        },
        Err(e) => UinputProbe {
            device_exists: true,
            can_create_virtual_device: false,
            detail: e,
        },
    }
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
pub fn probe_uinput() -> UinputProbe {
    UinputProbe {
        device_exists: false,
        can_create_virtual_device: false,
        detail: "uinput only supported on Linux/Android targets".to_string(),
    }
}
