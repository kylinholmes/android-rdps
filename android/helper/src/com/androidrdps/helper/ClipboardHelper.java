package com.androidrdps.helper;

import android.content.ClipData;
import android.os.IBinder;
import android.os.Process;

import java.lang.reflect.Method;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * Cross-ROM Android {@code IClipboard} bridge (Android 11–16+, both {@code root} UID 0 and
 * {@code shell} UID 2000). Supports reading/writing plain text clips and lightweight background
 * change polling with echo suppression.
 */
public final class ClipboardHelper implements AutoCloseable {
    public interface Listener {
        void onClipboardTextChanged(String text);
    }

    private static final int MAX_TEXT_CHARS = 512 * 1024;
    private static final long POLL_INTERVAL_MS = 350L;

    private final Object lock = new Object();
    private final AtomicBoolean running = new AtomicBoolean(false);
    private final Object clipboardService;
    private final Method getPrimaryClipMethod;
    private final Method setPrimaryClipMethod;
    private final String[] candidatePackages;

    private volatile String resolvedPackage;
    private String lastKnownText;
    private Thread watchThread;

    private ClipboardHelper(
            Object clipboardService,
            Method getPrimaryClipMethod,
            Method setPrimaryClipMethod,
            String[] candidatePackages) {
        this.clipboardService = clipboardService;
        this.getPrimaryClipMethod = getPrimaryClipMethod;
        this.setPrimaryClipMethod = setPrimaryClipMethod;
        this.candidatePackages = candidatePackages;
    }

    public static ClipboardHelper tryCreate() {
        try {
            Class<?> sm = Class.forName("android.os.ServiceManager");
            IBinder binder = (IBinder) sm.getDeclaredMethod("getService", String.class)
                    .invoke(null, "clipboard");
            if (binder == null) {
                return null;
            }
            Class<?> stub = Class.forName("android.content.IClipboard$Stub");
            Object svc = stub.getDeclaredMethod("asInterface", IBinder.class).invoke(null, binder);
            if (svc == null) {
                return null;
            }

            Method getM = findClipboardMethod(svc.getClass(), "getPrimaryClip", false);
            Method setM = findClipboardMethod(svc.getClass(), "setPrimaryClip", true);
            if (getM == null && setM == null) {
                return null;
            }

            int uid = Process.myUid();
            String[] pkgs;
            if (uid == 2000) {
                pkgs = new String[]{"com.android.shell"};
            } else if (uid == 0) {
                pkgs = new String[]{"root", "android", "com.android.shell"};
            } else {
                pkgs = new String[]{"com.android.shell", "android"};
            }

            return new ClipboardHelper(svc, getM, setM, pkgs);
        } catch (Throwable t) {
            System.err.println("rdps-helper clipboard init unavailable: " + DisplayCapture.unwrapMessage(t));
            return null;
        }
    }

    private static Method findClipboardMethod(Class<?> cls, String name, boolean expectClipDataFirst) {
        Method best = null;
        for (Method m : cls.getMethods()) {
            if (!name.equals(m.getName())) {
                continue;
            }
            Class<?>[] params = m.getParameterTypes();
            if (expectClipDataFirst) {
                if (params.length < 2 || params[0] != ClipData.class || params[1] != String.class) {
                    continue;
                }
            } else {
                if (params.length < 1 || params[0] != String.class) {
                    continue;
                }
            }
            if (!areSupportedTrailingParams(params, expectClipDataFirst ? 2 : 1)) {
                continue;
            }
            if (best == null || params.length > best.getParameterTypes().length) {
                best = m;
            }
        }
        return best;
    }

    private static boolean areSupportedTrailingParams(Class<?>[] params, int startIdx) {
        for (int i = startIdx; i < params.length; i++) {
            Class<?> p = params[i];
            if (p != String.class && p != int.class && p != boolean.class) {
                return false;
            }
        }
        return true;
    }

    private static Object[] buildArgs(Method m, ClipData clip, String pkg) {
        Class<?>[] params = m.getParameterTypes();
        Object[] args = new Object[params.length];
        int idx = 0;
        if (clip != null) {
            args[idx++] = clip;
        }
        args[idx++] = pkg;
        for (; idx < params.length; idx++) {
            Class<?> p = params[idx];
            if (p == String.class) {
                args[idx] = null; // attributionTag
            } else if (p == int.class) {
                args[idx] = 0; // userId = 0, deviceId = DEVICE_ID_DEFAULT (0)
            } else if (p == boolean.class) {
                args[idx] = Boolean.FALSE;
            }
        }
        return args;
    }

    public String readPrimaryText() {
        if (getPrimaryClipMethod == null) {
            return null;
        }
        String[] pkgs = resolvedPackage != null ? new String[]{resolvedPackage} : candidatePackages;
        for (String pkg : pkgs) {
            try {
                Object res = getPrimaryClipMethod.invoke(
                        clipboardService, buildArgs(getPrimaryClipMethod, null, pkg));
                resolvedPackage = pkg;
                if (!(res instanceof ClipData)) {
                    return null;
                }
                ClipData cd = (ClipData) res;
                if (cd.getItemCount() <= 0) {
                    return null;
                }
                CharSequence cs = cd.getItemAt(0).getText();
                if (cs == null) {
                    return null;
                }
                String text = cs.toString();
                if (text.length() > MAX_TEXT_CHARS) {
                    text = text.substring(0, MAX_TEXT_CHARS);
                }
                return text;
            } catch (Throwable ignored) {
            }
        }
        return null;
    }

    public boolean writePrimaryText(String text) {
        if (setPrimaryClipMethod == null || text == null) {
            return false;
        }
        String clamped = text.length() > MAX_TEXT_CHARS ? text.substring(0, MAX_TEXT_CHARS) : text;
        synchronized (lock) {
            // Update echo baseline BEFORE writing to Android clipboard so the monitor thread
            // never echoes Windows' clipboard back as a new Android copy event.
            lastKnownText = clamped;
        }
        ClipData clip = ClipData.newPlainText("rdps", clamped);
        String[] pkgs = resolvedPackage != null ? new String[]{resolvedPackage} : candidatePackages;
        for (String pkg : pkgs) {
            try {
                setPrimaryClipMethod.invoke(
                        clipboardService, buildArgs(setPrimaryClipMethod, clip, pkg));
                resolvedPackage = pkg;
                return true;
            } catch (Throwable t) {
                if (pkgs.length == 1) {
                    System.err.println("rdps-helper clipboard write failed: " + DisplayCapture.unwrapMessage(t));
                }
            }
        }
        return false;
    }

    public void startMonitoring(final Listener listener) {
        if (listener == null || getPrimaryClipMethod == null) {
            return;
        }
        if (!running.compareAndSet(false, true)) {
            return;
        }
        synchronized (lock) {
            // Snapshot current Android clipboard as baseline so connecting does not clobber
            // the Windows client's existing clipboard.
            lastKnownText = readPrimaryText();
        }
        watchThread = new Thread(() -> {
            while (running.get()) {
                try {
                    Thread.sleep(POLL_INTERVAL_MS);
                } catch (InterruptedException ignored) {
                    if (!running.get()) {
                        break;
                    }
                }
                if (!running.get()) {
                    break;
                }
                String current = readPrimaryText();
                if (current == null || current.isEmpty()) {
                    continue;
                }
                boolean changed = false;
                synchronized (lock) {
                    if (!current.equals(lastKnownText)) {
                        lastKnownText = current;
                        changed = true;
                    }
                }
                if (changed) {
                    try {
                        listener.onClipboardTextChanged(current);
                    } catch (Throwable ignored) {
                    }
                }
            }
        }, "rdps-clipboard-watch");
        watchThread.setDaemon(true);
        watchThread.start();
    }

    @Override
    public void close() {
        running.set(false);
        Thread t = watchThread;
        watchThread = null;
        if (t != null) {
            t.interrupt();
        }
    }
}
