package com.androidrdps.helper;

import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.PixelFormat;
import android.graphics.PorterDuff;
import android.os.Binder;
import android.os.IBinder;
import android.view.Display;
import android.view.Surface;
import android.view.SurfaceControl;

import java.lang.reflect.Method;
import java.lang.reflect.Proxy;

/**
 * Pure {@link SurfaceControl} GPU-composited mouse cursor layer on Display 0.
 *
 * <p>Attaches directly to Display 0 via {@code IWindowManager.addShellRoot} (Android 12–16+,
 * {@code SHELL_ROOT_LAYER_PIP -> TYPE_APPLICATION_OVERLAY}) with automatic fallback to
 * {@code SurfaceControl.Transaction.setLayerStack(sc, 0)} (Android 11). Requires zero
 * {@code ActivityThread} / {@code Context} / {@code WindowManager.addView} registration, creates no
 * {@code InputWindowHandle} (0% touch interception or untrusted-overlay occlusion), and renders
 * zero-copy into {@code VirtualDisplay -> MediaCodec.createInputSurface()}.
 */
public final class CursorOverlay implements AutoCloseable {
    // `ShellRoot.java`: layer 1 == SHELL_ROOT_LAYER_PIP (`TYPE_APPLICATION_OVERLAY` = 2038).
    private static final int SHELL_ROOT_LAYER_PIP = 1;

    private final Object lock = new Object();
    private final Binder lifetimeBinder = new Binder();

    private boolean enabled;
    private boolean closed = false;
    private boolean initAttempted = false;
    private int densityDpi;

    private SurfaceControl parentShellRoot;
    private SurfaceControl cursorSc;
    private Surface cursorSurface;
    private int boxSizePx;
    private int hotspotPx;
    private boolean currentlyVisible = false;
    private boolean lastDrawnPressed = false;
    private boolean hasDrawnOnce = false;
    private int lastX = Integer.MIN_VALUE;
    private int lastY = Integer.MIN_VALUE;

    private Path arrowPath;
    private Paint fillPaint;
    private Paint borderPaint;
    private Paint ringFillPaint;
    private Paint ringStrokePaint;
    private float ringRadius;

    public CursorOverlay(int initialDensityDpi, boolean initiallyEnabled) {
        this.densityDpi = initialDensityDpi > 0 ? initialDensityDpi : 420;
        this.enabled = initiallyEnabled;
    }

    public void setEnabled(boolean visible) {
        synchronized (lock) {
            if (closed || this.enabled == visible) {
                return;
            }
            this.enabled = visible;
            if (cursorSc != null) {
                try (SurfaceControl.Transaction tx = new SurfaceControl.Transaction()) {
                    tx.setVisibility(cursorSc, visible && lastX != Integer.MIN_VALUE);
                    tx.apply();
                    currentlyVisible = visible && lastX != Integer.MIN_VALUE;
                } catch (Throwable ignored) {
                }
            }
        }
    }

    public void updatePosition(int x, int y, boolean pressed) {
        synchronized (lock) {
            if (closed || !enabled) {
                return;
            }
            if (cursorSc == null) {
                if (initAttempted) {
                    return;
                }
                initAttempted = true;
                if (!initSurfaceControlLocked()) {
                    return;
                }
            }

            if (!hasDrawnOnce || pressed != lastDrawnPressed) {
                drawCursorBufferLocked(pressed);
                lastDrawnPressed = pressed;
                hasDrawnOnce = true;
            }

            int posX = x + 2;
            int posY = y + 2;
            if (posX != lastX || posY != lastY || !currentlyVisible) {
                try (SurfaceControl.Transaction tx = new SurfaceControl.Transaction()) {
                    tx.setPosition(cursorSc, posX, posY);
                    if (!currentlyVisible) {
                        tx.setVisibility(cursorSc, true);
                        currentlyVisible = true;
                    }
                    tx.apply();
                    lastX = posX;
                    lastY = posY;
                } catch (Throwable t) {
                    System.err.println("rdps-helper cursor move error: " + DisplayCapture.unwrapMessage(t));
                }
            }
        }
    }

    private boolean initSurfaceControlLocked() {
        try {
            float dpScale = Math.max(1.0f, densityDpi / 160.0f);
            // Draw the arrow tip at (1, 1) and position the SurfaceControl at (x + 2, y + 2)
            // so pixel (x, y) is strictly outside rdpsd-cursor's bounding frame. Combined with
            // IAccessibilityManager overlay attachment, setTrustedOverlay(true), and alpha=0.78f,
            // Android 12-16 InputDispatcher never drops touches as "untrusted occlusion".
            this.hotspotPx = 1;
            this.boxSizePx = Math.max(44, Math.round(30.0f * dpScale));
            initPaintsLocked(dpScale);

            SurfaceControl.Builder builder = new SurfaceControl.Builder()
                    .setName("rdpsd-cursor")
                    .setBufferSize(boxSizePx, boxSizePx)
                    .setFormat(PixelFormat.RGBA_8888)
                    .setOpaque(false)
                    .setHidden(true);

            // Tier 1 (Android 13-16+): attachAccessibilityOverlayToDisplay puts cursorSc in
            // Leaf:36:36 (highest DisplayArea above StatusBar, NotificationShade, & Taskbar)
            // and marks it trusted in WMS without requiring an AccessibilityService connection.
            SurfaceControl sc = builder.build();
            SurfaceControl parent = null;
            boolean attachedToA11y = tryAttachAccessibilityOverlay(sc);

            if (!attachedToA11y) {
                parent = tryAcquireShellRootParent();
                if (parent != null) {
                    try (SurfaceControl.Transaction reparentTx = new SurfaceControl.Transaction()) {
                        reparentTx.reparent(sc, parent);
                        reparentTx.apply();
                    }
                }
            }

            try (SurfaceControl.Transaction tx = new SurfaceControl.Transaction()) {
                trySetTrustedOverlay(tx, sc);
                tx.setAlpha(sc, 0.78f);
                if (attachedToA11y) {
                    tx.setLayer(sc, Integer.MAX_VALUE - 1);
                } else if (parent != null) {
                    tx.setVisibility(parent, true);
                    tx.setLayer(sc, Integer.MAX_VALUE - 1);
                } else {
                    // Android 11 (API 30) fallback: attach directly to Display 0 layerStack 0.
                    Method setLayerStack = SurfaceControl.Transaction.class.getDeclaredMethod(
                            "setLayerStack", SurfaceControl.class, int.class);
                    setLayerStack.setAccessible(true);
                    setLayerStack.invoke(tx, sc, 0);
                    tx.setLayer(sc, 1_000_000);
                }
                tx.apply();
            }

            this.parentShellRoot = parent;
            this.cursorSc = sc;
            this.cursorSurface = new Surface(sc);
            return true;
        } catch (Throwable t) {
            System.err.println("rdps-helper cursor init failed: " + DisplayCapture.unwrapMessage(t));
            releaseLocked();
            return false;
        }
    }

    private static boolean tryAttachAccessibilityOverlay(SurfaceControl sc) {
        try {
            Class<?> smClass = Class.forName("android.os.ServiceManager");
            IBinder binder = (IBinder) smClass.getDeclaredMethod("getService", String.class)
                    .invoke(null, "accessibility");
            if (binder == null) {
                return false;
            }
            Class<?> stubClass = Class.forName("android.view.accessibility.IAccessibilityManager$Stub");
            Object iam = stubClass.getDeclaredMethod("asInterface", IBinder.class).invoke(null, binder);
            if (iam == null) {
                return false;
            }
            Method attach = iam.getClass().getMethod(
                    "attachAccessibilityOverlayToDisplay", int.class, SurfaceControl.class);
            attach.invoke(iam, Display.DEFAULT_DISPLAY, sc);
            return true;
        } catch (Throwable ignored) {
            return false;
        }
    }

    private static void trySetTrustedOverlay(SurfaceControl.Transaction tx, SurfaceControl sc) {
        try {
            Method m = SurfaceControl.Transaction.class.getDeclaredMethod(
                    "setTrustedOverlay", SurfaceControl.class, boolean.class);
            m.setAccessible(true);
            m.invoke(tx, sc, true);
        } catch (Throwable ignored) {
        }
    }

    private SurfaceControl tryAcquireShellRootParent() {
        try {
            Class<?> wmg = Class.forName("android.view.WindowManagerGlobal");
            Object wms = wmg.getDeclaredMethod("getWindowManagerService").invoke(null);
            if (wms == null) {
                return null;
            }
            Class<?> iWindowClass = Class.forName("android.view.IWindow");
            Object iWindowProxy = Proxy.newProxyInstance(
                    iWindowClass.getClassLoader(),
                    new Class<?>[]{iWindowClass},
                    (proxy, method, args) -> {
                        String name = method.getName();
                        if ("asBinder".equals(name)) {
                            return lifetimeBinder;
                        }
                        if ("hashCode".equals(name)) {
                            return System.identityHashCode(proxy);
                        }
                        if ("equals".equals(name)) {
                            return proxy == (args != null && args.length > 0 ? args[0] : null);
                        }
                        return null;
                    });
            Method addShellRoot = wms.getClass().getMethod(
                    "addShellRoot", int.class, iWindowClass, int.class);
            Object res = addShellRoot.invoke(
                    wms, Display.DEFAULT_DISPLAY, iWindowProxy, SHELL_ROOT_LAYER_PIP);
            if (res instanceof SurfaceControl) {
                SurfaceControl sc = (SurfaceControl) res;
                if (sc.isValid()) {
                    return sc;
                }
            }
        } catch (Throwable ignored) {
            // Falls back to setLayerStack(0) on Android 11 or non-root UID.
        }
        return null;
    }

    private void initPaintsLocked(float dpScale) {
        this.ringRadius = 7.5f * dpScale;
        float h = 19.5f * dpScale;
        float w = 13.8f * dpScale;
        float hs = this.hotspotPx;

        Path p = new Path();
        p.moveTo(hs, hs);
        p.lineTo(hs, hs + h);
        p.lineTo(hs + 4.3f * dpScale, hs + 14.8f * dpScale);
        p.lineTo(hs + 7.8f * dpScale, hs + 21.8f * dpScale);
        p.lineTo(hs + 10.5f * dpScale, hs + 20.4f * dpScale);
        p.lineTo(hs + 7.0f * dpScale, hs + 13.6f * dpScale);
        p.lineTo(hs + w, hs + 13.6f * dpScale);
        p.close();
        this.arrowPath = p;

        fillPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        fillPaint.setStyle(Paint.Style.FILL);
        fillPaint.setColor(0xFFFFFFFF);

        borderPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        borderPaint.setStyle(Paint.Style.STROKE);
        borderPaint.setStrokeWidth(Math.max(2.0f, 1.5f * dpScale));
        borderPaint.setStrokeJoin(Paint.Join.ROUND);
        borderPaint.setColor(0xEE000000);

        ringFillPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        ringFillPaint.setStyle(Paint.Style.FILL);
        ringFillPaint.setColor(0x5500B0FF);

        ringStrokePaint = new Paint(Paint.ANTI_ALIAS_FLAG);
        ringStrokePaint.setStyle(Paint.Style.STROKE);
        ringStrokePaint.setStrokeWidth(Math.max(2.0f, 1.4f * dpScale));
        ringStrokePaint.setColor(0xDD00E5FF);
    }

    private void drawCursorBufferLocked(boolean pressed) {
        if (cursorSurface == null || !cursorSurface.isValid()) {
            return;
        }
        try {
            Canvas canvas = cursorSurface.lockCanvas(null);
            try {
                canvas.drawColor(0, PorterDuff.Mode.CLEAR);
                if (pressed) {
                    canvas.drawCircle(hotspotPx, hotspotPx, ringRadius, ringFillPaint);
                    canvas.drawCircle(hotspotPx, hotspotPx, ringRadius, ringStrokePaint);
                }
                canvas.drawPath(arrowPath, fillPaint);
                canvas.drawPath(arrowPath, borderPaint);
            } finally {
                cursorSurface.unlockCanvasAndPost(canvas);
            }
        } catch (Throwable t) {
            System.err.println("rdps-helper cursor draw error: " + DisplayCapture.unwrapMessage(t));
        }
    }

    private void releaseLocked() {
        if (cursorSurface != null) {
            try {
                cursorSurface.release();
            } catch (Throwable ignored) {
            }
            cursorSurface = null;
        }
        if (cursorSc != null) {
            try (SurfaceControl.Transaction tx = new SurfaceControl.Transaction()) {
                tx.setVisibility(cursorSc, false);
                tx.reparent(cursorSc, null);
                tryRemoveSurfaceControl(tx, cursorSc);
                tx.apply();
            } catch (Throwable ignored) {
            }
            try {
                cursorSc.release();
            } catch (Throwable ignored) {
            }
            cursorSc = null;
            currentlyVisible = false;
        }
        if (parentShellRoot != null) {
            try (SurfaceControl.Transaction tx = new SurfaceControl.Transaction()) {
                tx.setVisibility(parentShellRoot, false);
                tx.reparent(parentShellRoot, null);
                tryRemoveSurfaceControl(tx, parentShellRoot);
                tx.apply();
            } catch (Throwable ignored) {
            }
            try {
                parentShellRoot.release();
            } catch (Throwable ignored) {
            }
            parentShellRoot = null;
        }
    }

    private static void tryRemoveSurfaceControl(SurfaceControl.Transaction tx, SurfaceControl sc) {
        try {
            Method remove = SurfaceControl.Transaction.class.getDeclaredMethod("remove", SurfaceControl.class);
            remove.setAccessible(true);
            remove.invoke(tx, sc);
        } catch (Throwable ignored) {
        }
    }

    @Override
    public void close() {
        synchronized (lock) {
            if (closed) {
                return;
            }
            closed = true;
            releaseLocked();
        }
    }
}
