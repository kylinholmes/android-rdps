package com.androidrdps.helper;

import android.os.Build;
import android.os.IBinder;

import java.io.BufferedReader;
import java.io.File;
import java.io.InputStreamReader;
import java.lang.reflect.Method;

public final class DeviceStateHelper {
    private static final int POWER_MODE_OFF = 0;
    private static final int POWER_MODE_NORMAL = 2;

    private static volatile Class<?> cachedDisplayControlClass;
    private static volatile IBinder cachedPhysicalDisplayToken;
    private static volatile boolean loadedAndroidServers = false;

    private DeviceStateHelper() {}

    public static boolean hasLoadedAndroidServers() {
        return loadedAndroidServers;
    }

    public static boolean isInteractive() {
        try {
            Class<?> sm = Class.forName("android.os.ServiceManager");
            IBinder b = (IBinder) sm.getDeclaredMethod("getService", String.class)
                    .invoke(null, "power");
            if (b != null) {
                Class<?> stub = Class.forName("android.os.IPowerManager$Stub");
                Object pm = stub.getDeclaredMethod("asInterface", IBinder.class).invoke(null, b);
                Method isInteractive = pm.getClass().getMethod("isInteractive");
                return Boolean.TRUE.equals(isInteractive.invoke(pm));
            }
        } catch (Throwable ignored) {
        }
        return true;
    }

    public static Object getWindowManagerService() {
        // Priority 1 (Android 11-17+): direct ServiceManager lookup avoids WindowManagerGlobal's
        // static initializer, preventing Android 17's `IllegalStateException: ApplicationSharedMemory
        // not initialized` inside standalone `app_process`.
        try {
            Class<?> sm = Class.forName("android.os.ServiceManager");
            IBinder binder = (IBinder) sm.getDeclaredMethod("getService", String.class)
                    .invoke(null, "window");
            if (binder != null) {
                Class<?> stub = Class.forName("android.view.IWindowManager$Stub");
                Object wms = stub.getDeclaredMethod("asInterface", IBinder.class).invoke(null, binder);
                if (wms != null) {
                    return wms;
                }
            }
        } catch (Throwable ignored) {
        }
        try {
            Class<?> wmg = Class.forName("android.view.WindowManagerGlobal");
            return wmg.getDeclaredMethod("getWindowManagerService").invoke(null);
        } catch (Throwable ignored) {
            return null;
        }
    }

    public static boolean isKeyguardLocked() {
        try {
            Object wms = getWindowManagerService();
            if (wms != null) {
                Method m = wms.getClass().getMethod("isKeyguardLocked");
                return Boolean.TRUE.equals(m.invoke(wms));
            }
        } catch (Throwable ignored) {
        }
        return false;
    }

    /**
     * Logically wakes the Android device if the screen is asleep so SurfaceFlinger resumes
     * compositing Display 0 (including the Lockscreen / Keyguard) into our VirtualDisplay.
     *
     * @return {@code true} if a wakeup was triggered from sleep, {@code false} if already awake.
     */
    public static boolean wakeUpIfAsleep(InputBridge inputBridge) {
        if (isInteractive()) {
            return false;
        }
        boolean injected = false;
        if (inputBridge != null) {
            try {
                long now = android.os.SystemClock.uptimeMillis();
                android.view.KeyEvent down = new android.view.KeyEvent(
                        now,
                        now,
                        android.view.KeyEvent.ACTION_DOWN,
                        android.view.KeyEvent.KEYCODE_WAKEUP,
                        0,
                        0,
                        android.view.KeyCharacterMap.VIRTUAL_KEYBOARD,
                        0,
                        android.view.KeyEvent.FLAG_FROM_SYSTEM,
                        android.view.InputDevice.SOURCE_KEYBOARD);
                android.view.KeyEvent up = new android.view.KeyEvent(
                        now,
                        now,
                        android.view.KeyEvent.ACTION_UP,
                        android.view.KeyEvent.KEYCODE_WAKEUP,
                        0,
                        0,
                        android.view.KeyCharacterMap.VIRTUAL_KEYBOARD,
                        0,
                        android.view.KeyEvent.FLAG_FROM_SYSTEM,
                        android.view.InputDevice.SOURCE_KEYBOARD);
                inputBridge.inject(down);
                inputBridge.inject(up);
                injected = true;
            } catch (Throwable ignored) {
            }
        }
        if (!injected) {
            try {
                Process p = Runtime.getRuntime().exec(new String[]{"/system/bin/input", "keyevent", "KEYCODE_WAKEUP"});
                p.waitFor();
            } catch (Throwable ignored) {
            }
        }
        long deadline = android.os.SystemClock.uptimeMillis() + 700L;
        while (android.os.SystemClock.uptimeMillis() < deadline) {
            if (isInteractive()) {
                break;
            }
            try {
                Thread.sleep(35L);
            } catch (InterruptedException ignored) {
                break;
            }
        }
        return true;
    }

    public static boolean setPhysicalDisplayPowerOff(boolean off) {
        try {
            Class<?> sc = Class.forName("android.view.SurfaceControl");
            Method setPower = sc.getDeclaredMethod("setDisplayPowerMode", IBinder.class, int.class);
            setPower.setAccessible(true);
            IBinder token = cachedPhysicalDisplayToken;
            if (token == null) {
                token = acquirePhysicalDisplayToken(sc);
                cachedPhysicalDisplayToken = token;
            }
            if (token == null) {
                return false;
            }
            setPower.invoke(null, token, off ? POWER_MODE_OFF : POWER_MODE_NORMAL);
            return true;
        } catch (Throwable t) {
            cachedPhysicalDisplayToken = null;
            System.err.println("rdps-helper setDisplayPowerMode(" + off + ") failed: "
                    + DisplayCapture.unwrapMessage(t));
            return false;
        }
    }

    private static synchronized Class<?> loadDisplayControlClass() throws Exception {
        if (cachedDisplayControlClass != null) {
            return cachedDisplayControlClass;
        }
        File servicesJar = new File("/system/framework/services.jar");
        File nativeLib64 = new File("/system/lib64/libandroid_servers.so");
        File nativeLib32 = new File("/system/lib/libandroid_servers.so");
        if (!servicesJar.canRead() || (!nativeLib64.canRead() && !nativeLib32.canRead())) {
            return null;
        }
        String libDir = nativeLib64.canRead() ? "/system/lib64" : "/system/lib";
        Class<?> clf = Class.forName("com.android.internal.os.ClassLoaderFactory");
        Method createCl = clf.getDeclaredMethod(
                "createClassLoader",
                String.class,
                String.class,
                String.class,
                ClassLoader.class,
                int.class,
                boolean.class,
                String.class);
        ClassLoader cl = (ClassLoader) createCl.invoke(
                null,
                servicesJar.getPath(),
                libDir,
                null,
                ClassLoader.getSystemClassLoader(),
                0,
                true,
                null);
        Class<?> dc = cl.loadClass("com.android.server.display.DisplayControl");
        // Dynamically register DisplayControl's JNI methods via libandroid_servers.so's JNI_OnLoad
        // bound to the ClassLoader that owns DisplayControl (required on Android 14-16+).
        Method loadLib0 = Runtime.class.getDeclaredMethod("loadLibrary0", Class.class, String.class);
        loadLib0.setAccessible(true);
        loadLib0.invoke(Runtime.getRuntime(), dc, "android_servers");
        loadedAndroidServers = true;
        cachedDisplayControlClass = dc;
        return dc;
    }

    private static IBinder acquirePhysicalDisplayToken(Class<?> sc) throws Exception {
        if (Build.VERSION.SDK_INT < 34) {
            try {
                Method getInternal = sc.getDeclaredMethod("getInternalDisplayToken");
                Object tok = getInternal.invoke(null);
                if (tok instanceof IBinder) {
                    return (IBinder) tok;
                }
            } catch (NoSuchMethodException ignored) {
            }
            try {
                Method getIds = sc.getDeclaredMethod("getPhysicalDisplayIds");
                long[] ids = (long[]) getIds.invoke(null);
                if (ids != null && ids.length > 0) {
                    Method getTok = sc.getDeclaredMethod("getPhysicalDisplayToken", long.class);
                    Object tok = getTok.invoke(null, ids[0]);
                    if (tok instanceof IBinder) {
                        return (IBinder) tok;
                    }
                }
            } catch (NoSuchMethodException ignored) {
            }
        }

        Class<?> dc = loadDisplayControlClass();
        if (dc == null) {
            return null;
        }
        long[] ids = (long[]) dc.getDeclaredMethod("getPhysicalDisplayIds").invoke(null);
        if (ids == null || ids.length == 0) {
            return null;
        }
        Object tok = dc.getDeclaredMethod("getPhysicalDisplayToken", long.class).invoke(null, ids[0]);
        return tok instanceof IBinder ? (IBinder) tok : null;
    }

    public static final class RotationStatus {
        public final boolean available;
        public final int currentRotation;
        public final int accelerometerRotation;
        public final int userRotation;
        public final String detail;

        public RotationStatus(
                boolean available,
                int currentRotation,
                int accelerometerRotation,
                int userRotation,
                String detail) {
            this.available = available;
            this.currentRotation = currentRotation;
            this.accelerometerRotation = accelerometerRotation;
            this.userRotation = userRotation;
            this.detail = detail;
        }
    }

    public static final class PowerStatus {
        public final boolean screenInteractive;
        public final boolean displayPowerControlAvailable;
        public final String detail;

        public PowerStatus(
                boolean screenInteractive,
                boolean displayPowerControlAvailable,
                String detail) {
            this.screenInteractive = screenInteractive;
            this.displayPowerControlAvailable = displayPowerControlAvailable;
            this.detail = detail;
        }
    }

    public static RotationStatus probeRotation(int fallbackCurrentRot) {
        int accelRot = readSystemSettingInt("accelerometer_rotation", -1);
        int userRot = readSystemSettingInt("user_rotation", -1);
        try {
            Object wms = getWindowManagerService();
            if (wms == null) {
                return new RotationStatus(
                        false, fallbackCurrentRot, accelRot, userRot, "WindowManagerService is null");
            }
            Class<?> wmsClass = wms.getClass();
            int curRot = fallbackCurrentRot;
            try {
                Method getRot = wmsClass.getMethod("getDefaultDisplayRotation");
                curRot = ((Number) getRot.invoke(wms)).intValue();
            } catch (Throwable ignored) {
            }

            // Verify freezeRotation / thawRotation exist (Android 11-16 signature check).
            String methodFound = null;
            try {
                wmsClass.getMethod("freezeRotation", int.class, String.class);
                methodFound = "IWindowManager.freezeRotation(int, String)";
            } catch (NoSuchMethodException e1) {
                wmsClass.getMethod("freezeRotation", int.class);
                methodFound = "IWindowManager.freezeRotation(int)";
            }
            return new RotationStatus(true, curRot, accelRot, userRot, methodFound + " available");
        } catch (Throwable t) {
            return new RotationStatus(
                    false,
                    fallbackCurrentRot,
                    accelRot,
                    userRot,
                    DisplayCapture.unwrapMessage(t));
        }
    }

    public static PowerStatus probePower() {
        boolean interactive = true;
        try {
            Class<?> sm = Class.forName("android.os.ServiceManager");
            IBinder b = (IBinder) sm.getDeclaredMethod("getService", String.class)
                    .invoke(null, "power");
            if (b != null) {
                Class<?> stub = Class.forName("android.os.IPowerManager$Stub");
                Object pm = stub.getDeclaredMethod("asInterface", IBinder.class).invoke(null, b);
                Method isInteractive = pm.getClass().getMethod("isInteractive");
                interactive = Boolean.TRUE.equals(isInteractive.invoke(pm));
            }
        } catch (Throwable ignored) {
        }

        try {
            Class<?> sc = Class.forName("android.view.SurfaceControl");
            sc.getDeclaredMethod("setDisplayPowerMode", IBinder.class, int.class);
            String tokenSource = verifyPhysicalDisplayTokenApi(sc);
            if (tokenSource != null) {
                return new PowerStatus(
                        interactive,
                        true,
                        tokenSource + " + SurfaceControl.setDisplayPowerMode ready");
            }
            return new PowerStatus(
                    interactive,
                    false,
                    "setDisplayPowerMode found, but physical display token API unavailable");
        } catch (Throwable t) {
            return new PowerStatus(interactive, false, DisplayCapture.unwrapMessage(t));
        }
    }

    /**
     * Verifies physical display token lookup availability without eagerly linking
     * `libandroid_servers.so` during short-lived `--probe` runs (avoiding `system_server`
     * global C++ `atexit` destructor races in Bionic on Android 15/16).
     */
    private static String verifyPhysicalDisplayTokenApi(Class<?> sc) throws Exception {
        if (Build.VERSION.SDK_INT < 34) {
            try {
                Method getInternal = sc.getDeclaredMethod("getInternalDisplayToken");
                Object tok = getInternal.invoke(null);
                if (tok != null) {
                    return "SurfaceControl.getInternalDisplayToken";
                }
            } catch (NoSuchMethodException e) {
                Method getIds = sc.getDeclaredMethod("getPhysicalDisplayIds");
                long[] ids = (long[]) getIds.invoke(null);
                if (ids != null && ids.length > 0) {
                    Method getTok = sc.getDeclaredMethod("getPhysicalDisplayToken", long.class);
                    if (getTok.invoke(null, ids[0]) != null) {
                        return "SurfaceControl.getPhysicalDisplayToken";
                    }
                }
            }
        }

        // Android 14-16+ path: verify DisplayControl class & methods inside services.jar + native lib file.
        File servicesJar = new File("/system/framework/services.jar");
        File nativeLib64 = new File("/system/lib64/libandroid_servers.so");
        File nativeLib32 = new File("/system/lib/libandroid_servers.so");
        if (!servicesJar.canRead() || (!nativeLib64.canRead() && !nativeLib32.canRead())) {
            return null;
        }
        String libDir = nativeLib64.canRead() ? "/system/lib64" : "/system/lib";

        Class<?> clf = Class.forName("com.android.internal.os.ClassLoaderFactory");
        Method createCl = clf.getDeclaredMethod(
                "createClassLoader",
                String.class,
                String.class,
                String.class,
                ClassLoader.class,
                int.class,
                boolean.class,
                String.class);
        ClassLoader cl = (ClassLoader) createCl.invoke(
                null,
                servicesJar.getPath(),
                libDir,
                null,
                ClassLoader.getSystemClassLoader(),
                0,
                true,
                null);
        Class<?> dc = cl.loadClass("com.android.server.display.DisplayControl");
        dc.getDeclaredMethod("getPhysicalDisplayIds");
        dc.getDeclaredMethod("getPhysicalDisplayToken", long.class);
        return "DisplayControl(services.jar)";
    }

    private static int readSystemSettingInt(String key, int def) {
        Process p = null;
        try {
            p = new ProcessBuilder("/system/bin/settings", "get", "system", key).start();
            try (BufferedReader br = new BufferedReader(new InputStreamReader(p.getInputStream()))) {
                String line = br.readLine();
                p.waitFor();
                if (line != null) {
                    return Integer.parseInt(line.trim());
                }
            }
        } catch (Throwable ignored) {
        } finally {
            if (p != null) {
                p.destroy();
            }
        }
        return def;
    }
}
