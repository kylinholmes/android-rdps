package com.androidrdps.helper;

import android.os.SystemClock;
import android.view.InputDevice;
import android.view.InputEvent;
import android.view.MotionEvent;

import java.lang.reflect.Method;

public final class InputBridge {
    private static final int INJECT_INPUT_EVENT_MODE_ASYNC = 0;

    private final Object targetInstance;
    private final Method injectMethod;
    private final String sourceClassName;

    private InputBridge(Object targetInstance, Method injectMethod, String sourceClassName) {
        this.targetInstance = targetInstance;
        this.injectMethod = injectMethod;
        this.sourceClassName = sourceClassName;
    }

    public static final class ProbeOutcome {
        public final boolean available;
        public final boolean mouseHoverInjected;
        public final String detail;

        public ProbeOutcome(boolean available, boolean mouseHoverInjected, String detail) {
            this.available = available;
            this.mouseHoverInjected = mouseHoverInjected;
            this.detail = detail;
        }
    }

    public static InputBridge resolve() throws Exception {
        // Android 14+ uses InputManagerGlobal.getInstance(); Android 11-13 uses InputManager.getInstance().
        String[] candidates = new String[]{
                "android.hardware.input.InputManagerGlobal",
                "android.hardware.input.InputManager"
        };
        Throwable lastErr = null;
        for (String clsName : candidates) {
            try {
                Class<?> cls = Class.forName(clsName);
                Method getInstance = cls.getDeclaredMethod("getInstance");
                getInstance.setAccessible(true);
                Object instance = getInstance.invoke(null);
                Method inject = cls.getDeclaredMethod(
                        "injectInputEvent", InputEvent.class, int.class);
                inject.setAccessible(true);
                return new InputBridge(instance, inject, cls.getSimpleName());
            } catch (Throwable t) {
                lastErr = t;
            }
        }
        throw new IllegalStateException(
                "InputManager lookup failed: "
                        + (lastErr != null ? DisplayCapture.unwrapMessage(lastErr) : "unknown"));
    }

    public boolean inject(InputEvent event) throws Exception {
        Object res = injectMethod.invoke(targetInstance, event, INJECT_INPUT_EVENT_MODE_ASYNC);
        return Boolean.TRUE.equals(res);
    }

    public static ProbeOutcome probe(int centerX, int centerY) {
        try {
            InputBridge bridge = resolve();
            long now = SystemClock.uptimeMillis();
            MotionEvent.PointerProperties[] props = new MotionEvent.PointerProperties[1];
            props[0] = new MotionEvent.PointerProperties();
            props[0].id = 0;
            props[0].toolType = MotionEvent.TOOL_TYPE_MOUSE;

            MotionEvent.PointerCoords[] coords = new MotionEvent.PointerCoords[1];
            coords[0] = new MotionEvent.PointerCoords();
            coords[0].x = centerX;
            coords[0].y = centerY;

            MotionEvent hover = MotionEvent.obtain(
                    now,
                    now,
                    MotionEvent.ACTION_HOVER_MOVE,
                    1,
                    props,
                    coords,
                    0,
                    0,
                    1.0f,
                    1.0f,
                    0,
                    0,
                    InputDevice.SOURCE_MOUSE,
                    0);
            try {
                boolean ok = bridge.inject(hover);
                return new ProbeOutcome(
                        ok,
                        ok,
                        bridge.sourceClassName + ".injectInputEvent(SOURCE_MOUSE) returned " + ok);
            } finally {
                hover.recycle();
            }
        } catch (Throwable t) {
            return new ProbeOutcome(false, false, DisplayCapture.unwrapMessage(t));
        }
    }
}
