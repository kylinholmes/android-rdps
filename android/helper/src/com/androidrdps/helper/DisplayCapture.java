package com.androidrdps.helper;

import android.graphics.PixelFormat;
import android.graphics.Rect;
import android.hardware.display.DisplayManager;
import android.hardware.display.VirtualDisplay;
import android.media.ImageReader;
import android.os.Build;
import android.os.IBinder;
import android.view.Display;
import android.view.Surface;

import java.lang.reflect.Field;
import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;

public final class DisplayCapture {
    private DisplayCapture() {}

    public static final class DisplaySnapshot {
        public final int logicalWidth;
        public final int logicalHeight;
        public final int densityDpi;
        public final int rotation;
        public final int layerStack;

        public DisplaySnapshot(int logicalWidth, int logicalHeight, int densityDpi, int rotation, int layerStack) {
            this.logicalWidth = logicalWidth;
            this.logicalHeight = logicalHeight;
            this.densityDpi = densityDpi;
            this.rotation = rotation;
            this.layerStack = layerStack;
        }
    }

    public static final class ProbeOutcome {
        public final boolean available;
        public final String detail;

        public ProbeOutcome(boolean available, String detail) {
            this.available = available;
            this.detail = detail;
        }
    }

    public interface CaptureHandle extends AutoCloseable {
        String backendName();
        @Override
        void close();
    }

    public static DisplaySnapshot queryDefaultDisplay() throws Exception {
        Class<?> dmgClass = Class.forName("android.hardware.display.DisplayManagerGlobal");
        Object dmg = dmgClass.getDeclaredMethod("getInstance").invoke(null);
        Object displayInfo = dmgClass.getDeclaredMethod("getDisplayInfo", int.class)
                .invoke(dmg, Display.DEFAULT_DISPLAY);
        if (displayInfo == null) {
            throw new IllegalStateException("DisplayManagerGlobal.getDisplayInfo(0) returned null");
        }
        Class<?> diClass = displayInfo.getClass();
        int w = getIntField(diClass, displayInfo, "logicalWidth");
        int h = getIntField(diClass, displayInfo, "logicalHeight");
        int dpi = getIntField(diClass, displayInfo, "logicalDensityDpi");
        int rot = getIntField(diClass, displayInfo, "rotation");
        int stack = getIntFieldOrDefault(diClass, displayInfo, "layerStack", 0);
        return new DisplaySnapshot(w, h, dpi, rot, stack);
    }

    public static ProbeOutcome probeDisplayManager(int testW, int testH) {
        ImageReader reader = null;
        CaptureHandle handle = null;
        try {
            reader = ImageReader.newInstance(testW, testH, PixelFormat.RGBA_8888, 2);
            handle = openDisplayManager("rdpsd-probe-dm", testW, testH, reader.getSurface());
            return new ProbeOutcome(true, "DisplayManager.createVirtualDisplay(mirror=0) succeeded");
        } catch (Throwable t) {
            return new ProbeOutcome(false, unwrapMessage(t));
        } finally {
            if (handle != null) {
                handle.close();
            }
            if (reader != null) {
                reader.close();
            }
        }
    }

    public static ProbeOutcome probeSurfaceControl(DisplaySnapshot snap, int testW, int testH) {
        ImageReader reader = null;
        CaptureHandle handle = null;
        try {
            reader = ImageReader.newInstance(testW, testH, PixelFormat.RGBA_8888, 2);
            handle = openSurfaceControl("rdpsd-probe-sc", snap, testW, testH, reader.getSurface());
            return new ProbeOutcome(true, "SurfaceControl.createDisplay + transaction projection succeeded");
        } catch (Throwable t) {
            return new ProbeOutcome(false, unwrapMessage(t));
        } finally {
            if (handle != null) {
                handle.close();
            }
            if (reader != null) {
                reader.close();
            }
        }
    }

    public static CaptureHandle openBestCapture(
            String name, DisplaySnapshot snap, int targetW, int targetH, Surface surface) throws Exception {
        // Android 14+ prefers DisplayManager first; Android 11-13 tries DisplayManager then SurfaceControl.
        try {
            return openDisplayManager(name, targetW, targetH, surface);
        } catch (Throwable dmErr) {
            try {
                return openSurfaceControl(name, snap, targetW, targetH, surface);
            } catch (Throwable scErr) {
                throw new IllegalStateException(
                        "DisplayManager failed (" + unwrapMessage(dmErr)
                                + "); SurfaceControl failed (" + unwrapMessage(scErr) + ")");
            }
        }
    }

    public static CaptureHandle openDisplayManager(
            String name, int width, int height, Surface surface) throws Exception {
        // Priority A1 (Android 14-17+): Attempt VirtualDisplayConfig with VIRTUAL_DISPLAY_FLAG_SECURE
        // + AUTO_MIRROR so privileged/Root sessions can mirror FLAG_SECURE lockscreen/password layers.
        // Non-root `shell` (UID 2000) typically gets SecurityException and falls through in <1ms to A2.
        CaptureHandle secureHandle = tryOpenSecureDisplayManager(name, width, height, surface);
        if (secureHandle != null) {
            return secureHandle;
        }

        // Priority A2 (Android 12-17+): Standard hidden static API:
        // DisplayManager.createVirtualDisplay(String name, int width, int height, int displayIdToMirror, Surface surface)
        Method m = DisplayManager.class.getDeclaredMethod(
                "createVirtualDisplay",
                String.class,
                int.class,
                int.class,
                int.class,
                Surface.class);
        m.setAccessible(true);
        final VirtualDisplay vd = (VirtualDisplay) m.invoke(
                null, name, width, height, Display.DEFAULT_DISPLAY, surface);
        if (vd == null) {
            throw new IllegalStateException("DisplayManager.createVirtualDisplay returned null");
        }
        return wrapVirtualDisplay(vd, "DisplayManager");
    }

    private static CaptureHandle tryOpenSecureDisplayManager(
            String name, int width, int height, Surface surface) {
        if (Build.VERSION.SDK_INT < 34) {
            return null;
        }
        try {
            Class<?> builderCls = Class.forName("android.hardware.display.VirtualDisplayConfig$Builder");
            Object builder = builderCls
                    .getConstructor(String.class, int.class, int.class, int.class)
                    .newInstance(name, width, height, 1);
            builderCls.getMethod("setSurface", Surface.class).invoke(builder, surface);
            int flags = DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR
                    | DisplayManager.VIRTUAL_DISPLAY_FLAG_SECURE;
            builderCls.getMethod("setFlags", int.class).invoke(builder, flags);
            Method setMirror = builderCls.getDeclaredMethod("setDisplayIdToMirror", int.class);
            setMirror.setAccessible(true);
            setMirror.invoke(builder, Display.DEFAULT_DISPLAY);
            Object config = builderCls.getMethod("build").invoke(builder);

            Class<?> dmgCls = Class.forName("android.hardware.display.DisplayManagerGlobal");
            Object dmg = dmgCls.getDeclaredMethod("getInstance").invoke(null);
            for (Method m : dmgCls.getDeclaredMethods()) {
                if (!"createVirtualDisplay".equals(m.getName())) {
                    continue;
                }
                Class<?>[] params = m.getParameterTypes();
                int cfgIdx = -1;
                for (int i = 0; i < params.length; i++) {
                    if (params[i].getName().equals("android.hardware.display.VirtualDisplayConfig")) {
                        cfgIdx = i;
                        break;
                    }
                }
                if (cfgIdx < 0) {
                    continue;
                }
                m.setAccessible(true);
                Object[] args = new Object[params.length];
                args[cfgIdx] = config;
                Object res = m.invoke(dmg, args);
                if (res instanceof VirtualDisplay) {
                    return wrapVirtualDisplay((VirtualDisplay) res, "DisplayManager(secure)");
                }
            }
        } catch (Throwable ignored) {
            // Expected on non-root UID 2000 (lacks CAPTURE_SECURE_VIDEO_OUTPUT); falls back cleanly.
        }
        return null;
    }

    private static CaptureHandle wrapVirtualDisplay(final VirtualDisplay vd, final String backend) {
        return new CaptureHandle() {
            @Override
            public String backendName() {
                return backend;
            }

            @Override
            public void close() {
                try {
                    vd.release();
                } catch (Throwable ignored) {
                }
            }
        };
    }

    public static CaptureHandle openSurfaceControl(
            String name, DisplaySnapshot snap, int width, int height, Surface surface) throws Exception {
        final Class<?> sc = Class.forName("android.view.SurfaceControl");
        Method createDisplay = sc.getDeclaredMethod("createDisplay", String.class, boolean.class);
        createDisplay.setAccessible(true);

        // Android 12+ throws SecurityException if non-system process passes secure=true.
        boolean secure = Build.VERSION.SDK_INT < 30;
        final IBinder token = (IBinder) createDisplay.invoke(null, name, secure);
        if (token == null) {
            throw new IllegalStateException("SurfaceControl.createDisplay returned null token");
        }

        try {
            Method openTx = sc.getDeclaredMethod("openTransaction");
            Method closeTx = sc.getDeclaredMethod("closeTransaction");
            Method setSurface = sc.getDeclaredMethod("setDisplaySurface", IBinder.class, Surface.class);
            Method setProj = sc.getDeclaredMethod(
                    "setDisplayProjection", IBinder.class, int.class, Rect.class, Rect.class);
            Method setStack = sc.getDeclaredMethod("setDisplayLayerStack", IBinder.class, int.class);

            openTx.invoke(null);
            try {
                setSurface.invoke(null, token, surface);
                setProj.invoke(
                        null,
                        token,
                        0,
                        new Rect(0, 0, snap.logicalWidth, snap.logicalHeight),
                        new Rect(0, 0, width, height));
                setStack.invoke(null, token, snap.layerStack);
            } finally {
                closeTx.invoke(null);
            }
        } catch (Throwable t) {
            destroySurfaceControlDisplay(sc, token);
            if (t instanceof Exception) {
                throw (Exception) t;
            }
            throw new RuntimeException(t);
        }

        return new CaptureHandle() {
            @Override
            public String backendName() {
                return "SurfaceControl";
            }

            @Override
            public void close() {
                destroySurfaceControlDisplay(sc, token);
            }
        };
    }

    private static void destroySurfaceControlDisplay(Class<?> sc, IBinder token) {
        try {
            Method destroy = sc.getDeclaredMethod("destroyDisplay", IBinder.class);
            destroy.setAccessible(true);
            destroy.invoke(null, token);
        } catch (Throwable ignored) {
        }
    }

    private static int getIntField(Class<?> cls, Object obj, String name) throws Exception {
        Field f = cls.getDeclaredField(name);
        f.setAccessible(true);
        return f.getInt(obj);
    }

    private static int getIntFieldOrDefault(Class<?> cls, Object obj, String name, int def) {
        try {
            return getIntField(cls, obj, name);
        } catch (Throwable t) {
            return def;
        }
    }

    public static String unwrapMessage(Throwable t) {
        if (t instanceof InvocationTargetException && t.getCause() != null) {
            t = t.getCause();
        }
        String msg = t.getMessage();
        return t.getClass().getSimpleName() + (msg != null ? ": " + msg : "");
    }
}
