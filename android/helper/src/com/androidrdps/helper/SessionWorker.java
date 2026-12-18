package com.androidrdps.helper;

import android.graphics.PixelFormat;
import android.media.Image;
import android.media.ImageReader;
import android.media.MediaCodec;
import android.net.LocalSocket;
import android.net.LocalSocketAddress;
import android.os.Build;
import android.os.SystemClock;
import android.view.Display;
import android.view.InputDevice;
import android.view.KeyCharacterMap;
import android.view.KeyEvent;
import android.view.MotionEvent;

import org.json.JSONObject;

import java.io.EOFException;
import java.io.InputStream;
import java.io.OutputStream;
import java.lang.reflect.Method;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.charset.StandardCharsets;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;

public final class SessionWorker {
    private static final int IPC_MAGIC = 0x52445053; // "RDPS"
    private static final short IPC_VERSION = 1;
    private static final short MSG_CONTROL_JSON = 1;
    private static final short MSG_EVENT_JSON = 2;
    private static final short MSG_VIDEO_AU = 3;
    private static final short MSG_INPUT_CMD = 4;
    private static final short MSG_AUDIO_PCM = 5;

    private static final int FLAG_KEYFRAME = 1 << 0;
    private static final int FLAG_RAW_RGBA = 1 << 4;

    private static final int FIXED_TO_USER_ROTATION_DEFAULT = 0;
    private static final int FIXED_TO_USER_ROTATION_ENABLED = 2;
    private static final int BUTTON_PRIMARY = 1;

    private final Object writeLock = new Object();
    private final Object rotationLock = new Object();
    private final AtomicBoolean running = new AtomicBoolean(true);
    private final AtomicBoolean captureRunning = new AtomicBoolean(false);

    private OutputStream out;
    private InputBridge inputBridge;
    private CursorOverlay cursorOverlay;
    private ClipboardHelper clipboardHelper;
    private volatile AudioCapture audioCapture;
    private volatile DisplayCapture.DisplaySnapshot currentDisplay;
    private Thread captureThread;
    private volatile AvcEncoder.StreamingSession activeAvcSession;
    private boolean touchDragging = false;
    private long touchDownTime = 0L;
    private int lastTouchX = 0;
    private int lastTouchY = 0;
    private int activeSecondaryButtons = 0;
    private long secondaryDownTime = 0L;
    private boolean hovering = false;
    private final long[] keyDownTimes = new long[320];
    private volatile boolean desiredScreenOff = false;
    private volatile boolean screenTurnedOff = false;
    private volatile boolean lastKeyguardLocked = false;
    private volatile long rapidScreenOffUntilMs = 0L;
    private volatile long lastScreenOffAssertMs = 0L;
    private volatile long lastMidSessionWakeCheckMs = 0L;
    private final AtomicInteger screenOffBurstGen = new AtomicInteger(0);
    private boolean rotationOverridden = false;
    private boolean initialRotationFrozen = false;
    private int initialRotation = 0;

    public void run(String socketPath) throws Exception {
        try (LocalSocket sock = new LocalSocket()) {
            sock.connect(new LocalSocketAddress(socketPath, LocalSocketAddress.Namespace.FILESYSTEM));
            runStreams(sock.getInputStream(), sock.getOutputStream());
        }
    }

    public void runStreams(InputStream in, OutputStream outStream) throws Exception {
        try {
            inputBridge = InputBridge.resolve();
        } catch (Throwable ignored) {
            inputBridge = null;
        }

        currentDisplay = DisplayCapture.queryDefaultDisplay();
        this.out = outStream;
        cursorOverlay = new CursorOverlay(currentDisplay.densityDpi, true);
        clipboardHelper = ClipboardHelper.tryCreate();
        if (clipboardHelper != null) {
            clipboardHelper.startMonitoring(this::sendClipboardChangedEvent);
        }

        // Register a JVM shutdown hook so SIGTERM (including Linux PR_SET_PDEATHSIG=SIGTERM if
        // rdpsd dies unexpectedly) immediately removes the SurfaceFlinger cursor layer and
        // restores physical display power & rotation in <1ms, preventing zombie cursor layers.
        final CursorOverlay overlayForHook = cursorOverlay;
        Thread shutdownHook = new Thread(() -> {
            running.set(false);
            try {
                overlayForHook.close();
            } catch (Throwable ignored) {
            }
            try {
                stopAudioCapture();
            } catch (Throwable ignored) {
            }
            try {
                if (screenTurnedOff) {
                    DeviceStateHelper.setPhysicalDisplayPowerOff(false);
                    screenTurnedOff = false;
                }
            } catch (Throwable ignored) {
            }
            try {
                restoreRotationIfNeeded();
            } catch (Throwable ignored) {
            }
            if (DeviceStateHelper.hasLoadedAndroidServers()) {
                Runtime.getRuntime().halt(0);
            }
        }, "rdps-helper-shutdown");
        try {
            Runtime.getRuntime().addShutdownHook(shutdownHook);
        } catch (Throwable ignored) {
            shutdownHook = null;
        }

        try {
            sendDisplayInfoEvent(currentDisplay);

            byte[] hdrBuf = new byte[24];
            while (running.get()) {
                try {
                    readFully(in, hdrBuf, 0, 24);
                } catch (EOFException eof) {
                    break;
                }
                ByteBuffer bb = ByteBuffer.wrap(hdrBuf).order(ByteOrder.LITTLE_ENDIAN);
                int magic = bb.getInt();
                short ver = bb.getShort();
                short msgType = bb.getShort();
                bb.getLong(); // pts_us
                bb.getInt();  // flags
                int payloadLen = bb.getInt();

                if (magic != IPC_MAGIC || ver != IPC_VERSION || payloadLen < 0 || payloadLen > 16 * 1024 * 1024) {
                    throw new IllegalStateException("invalid IPC header from rdpsd");
                }
                byte[] payload = new byte[payloadLen];
                if (payloadLen > 0) {
                    readFully(in, payload, 0, payloadLen);
                }
                String json = new String(payload, StandardCharsets.UTF_8);

                if (msgType == MSG_CONTROL_JSON) {
                    handleControl(json);
                } else if (msgType == MSG_INPUT_CMD) {
                    handleInput(json);
                }
            }
        } finally {
            running.set(false);
            desiredScreenOff = false;
            screenOffBurstGen.incrementAndGet();
            // Remove SurfaceFlinger cursor overlay VERY FIRST (<1ms) so no orphan layer can ever
            // remain attached to `Accessibility Overlays` even on rapid disconnect or shutdown.
            if (cursorOverlay != null) {
                cursorOverlay.close();
            }
            if (clipboardHelper != null) {
                clipboardHelper.close();
            }
            stopAudioCapture();
            cancelActiveTouchIfNeeded();
            // Restore physical display power & rotation before stopping MediaCodec
            // (stopCapture can take ~200-500ms), ensuring clean state even under fast disconnect.
            if (screenTurnedOff) {
                DeviceStateHelper.setPhysicalDisplayPowerOff(false);
                screenTurnedOff = false;
            }
            restoreRotationIfNeeded();
            stopCapture();
            if (shutdownHook != null) {
                try {
                    Runtime.getRuntime().removeShutdownHook(shutdownHook);
                } catch (Throwable ignored) {
                }
            }
            if (DeviceStateHelper.hasLoadedAndroidServers()) {
                // Avoid Bionic C++ atexit destructor crash in libandroid_servers.so on Android 15/16.
                Runtime.getRuntime().halt(0);
            }
        }
    }

    private void sendDisplayInfoEvent(DisplayCapture.DisplaySnapshot snap) throws Exception {
        int[] align = AvcEncoder.queryPreferredAlignment(isEmulatorBuild());
        String json = new JsonWriter()
                .beginObject()
                .key("event").value("display_info")
                .key("logical_width").value(snap.logicalWidth)
                .key("logical_height").value(snap.logicalHeight)
                .key("density_dpi").value(snap.densityDpi)
                .key("rotation").value(snap.rotation)
                .key("align_w").value(align[0])
                .key("align_h").value(align[1])
                .key("has_hw_avc").value(align[2] == 1)
                .endObject()
                .toString();
        writeFrame(MSG_EVENT_JSON, 0L, 0, json.getBytes(StandardCharsets.UTF_8));
    }

    private void handleControl(String json) {
        String cmd = extractJsonString(json, "cmd");
        if ("start_avc".equals(cmd)) {
            int w = extractJsonInt(json, "width", 576);
            int h = extractJsonInt(json, "height", 1280);
            int fps = extractJsonInt(json, "fps", 30);
            int bitrateKbps = extractJsonInt(json, "bitrate_kbps", 8000);
            int keyframeIntervalS = extractJsonInt(json, "keyframe_interval_s", 2);
            boolean allowSw = extractJsonBool(json, "allow_sw") || isEmulatorBuild();
            startAvcCapture(w, h, fps, bitrateKbps * 1000, keyframeIntervalS, allowSw);
        } else if ("request_keyframe".equals(cmd)) {
            AvcEncoder.StreamingSession s = activeAvcSession;
            if (s != null) {
                s.requestSyncFrame();
            }
        } else if ("set_bitrate".equals(cmd)) {
            int bitrateKbps = extractJsonInt(json, "bitrate_kbps", 0);
            AvcEncoder.StreamingSession s = activeAvcSession;
            if (s != null && bitrateKbps >= 200) {
                s.updateBitrate(bitrateKbps * 1000);
            }
        } else if ("start_rgba".equals(cmd)) {
            int w = extractJsonInt(json, "width", 576);
            int h = extractJsonInt(json, "height", 1280);
            int fps = extractJsonInt(json, "fps", 10);
            startRgbaCapture(w, h, Math.max(1, Math.min(30, fps)));
        } else if ("set_cursor".equals(cmd)) {
            boolean visible = extractJsonBool(json, "visible");
            if (cursorOverlay != null) {
                cursorOverlay.setEnabled(visible);
            }
        } else if ("set_screen_off".equals(cmd)) {
            boolean off = extractJsonBool(json, "off");
            applyScreenOffState(off);
        } else if ("set_clipboard".equals(cmd)) {
            if (clipboardHelper != null) {
                String text = extractJsonStringFull(json, "text");
                if (text != null) {
                    clipboardHelper.writePrimaryText(text);
                }
            }
        } else if ("start_audio".equals(cmd)) {
            int sampleRate = extractJsonInt(json, "sample_rate", 48000);
            int channels = extractJsonInt(json, "channels", 2);
            startAudioCapture(sampleRate, channels);
        } else if ("stop_audio".equals(cmd)) {
            stopAudioCapture();
        } else if ("stop".equals(cmd)) {
            stopAudioCapture();
            stopCapture();
        }
    }

    private synchronized void startAudioCapture(int sampleRate, int channels) {
        stopAudioCapture();
        AudioCapture cap = new AudioCapture(sampleRate, channels, (ptsUs, pcm, len) -> {
            if (!running.get()) {
                return;
            }
            try {
                writeFrame(MSG_AUDIO_PCM, ptsUs, 0, pcm, len);
            } catch (Throwable ignored) {
            }
        });
        audioCapture = cap;
        cap.start();
    }

    private synchronized void stopAudioCapture() {
        AudioCapture cap = audioCapture;
        audioCapture = null;
        if (cap != null) {
            try {
                cap.close();
            } catch (Throwable ignored) {
            }
        }
    }

    private void sendClipboardChangedEvent(String text) {
        if (!running.get() || text == null || text.isEmpty()) {
            return;
        }
        try {
            String json = new JsonWriter()
                    .beginObject()
                    .key("event").value("clipboard_changed")
                    .key("text").value(text)
                    .endObject()
                    .toString();
            writeFrame(MSG_EVENT_JSON, 0L, 0, json.getBytes(StandardCharsets.UTF_8));
        } catch (Throwable ignored) {
        }
    }

    private void applyScreenOffState(boolean off) {
        desiredScreenOff = off;
        if (off) {
            if (DeviceStateHelper.isInteractive()) {
                if (DeviceStateHelper.setPhysicalDisplayPowerOff(true)) {
                    screenTurnedOff = true;
                    lastScreenOffAssertMs = SystemClock.uptimeMillis();
                }
                enforceScreenOffBurstAsync();
            }
        } else {
            screenOffBurstGen.incrementAndGet();
            rapidScreenOffUntilMs = 0L;
            if (screenTurnedOff) {
                DeviceStateHelper.setPhysicalDisplayPowerOff(false);
                screenTurnedOff = false;
            }
        }
    }

    /**
     * Ensures the Android device is logically awake (so SurfaceFlinger composites Display 0
     * including the Lockscreen) when an RDP stream begins. When {@code desiredScreenOff} is enabled,
     * immediately re-clamps the physical panel to {@code POWER_MODE_OFF} across the wake transition
     * and keeps it dark through Keyguard unlock.
     */
    private void ensureDeviceAwakeForStream() {
        lastKeyguardLocked = DeviceStateHelper.isKeyguardLocked();
        boolean woke = DeviceStateHelper.wakeUpIfAsleep(inputBridge);
        if (desiredScreenOff) {
            if (DeviceStateHelper.setPhysicalDisplayPowerOff(true)) {
                screenTurnedOff = true;
                lastScreenOffAssertMs = SystemClock.uptimeMillis();
            }
            enforceScreenOffBurstAsync();
        } else if (woke) {
            lastKeyguardLocked = DeviceStateHelper.isKeyguardLocked();
        }
    }

    /**
     * Rapidly re-asserts {@code POWER_MODE_OFF} across asynchronous {@code DisplayPowerController}
     * / Keyguard-dismiss transitions (wake or unlock) so the physical screen stays black after
     * unlocking the device remotely.
     */
    private void enforceScreenOffBurstAsync() {
        if (!desiredScreenOff || !running.get()) {
            return;
        }
        final int gen = screenOffBurstGen.incrementAndGet();
        rapidScreenOffUntilMs = SystemClock.uptimeMillis() + 3500L;
        Thread t = new Thread(() -> {
            final long[] delaysMs = new long[]{0L, 45L, 120L, 260L, 500L, 900L, 1500L};
            long prev = 0L;
            for (long target : delaysMs) {
                long sleep = target - prev;
                prev = target;
                if (sleep > 0L) {
                    try {
                        Thread.sleep(sleep);
                    } catch (InterruptedException ignored) {
                        return;
                    }
                }
                if (!running.get() || !desiredScreenOff || screenOffBurstGen.get() != gen) {
                    return;
                }
                if (DeviceStateHelper.setPhysicalDisplayPowerOff(true)) {
                    screenTurnedOff = true;
                    lastScreenOffAssertMs = SystemClock.uptimeMillis();
                }
            }
        }, "rdps-screenoff-guard");
        t.setDaemon(true);
        t.start();
    }

    private void pollDisplayAndPowerState() {
        pollExternalDisplayRotationChange();
        boolean lockedNow = DeviceStateHelper.isKeyguardLocked();
        if (lastKeyguardLocked && !lockedNow) {
            // Device just transitioned from locked -> unlocked; immediately clamp physical panel
            // back to POWER_MODE_OFF when turn_screen_off is active so it remains dark post-unlock.
            if (desiredScreenOff) {
                enforceScreenOffBurstAsync();
            }
        }
        lastKeyguardLocked = lockedNow;

        if (desiredScreenOff) {
            long nowMs = SystemClock.uptimeMillis();
            long interval = nowMs < rapidScreenOffUntilMs ? 250L : 1000L;
            if (nowMs - lastScreenOffAssertMs >= interval) {
                if (DeviceStateHelper.setPhysicalDisplayPowerOff(true)) {
                    screenTurnedOff = true;
                }
                lastScreenOffAssertMs = nowMs;
            }
        }
    }

    /**
     * Zero-copy GPU -> Surface (DMA-BUF) -> Hardware MediaCodec H.264 streaming loop.
     * No pixel buffer ever enters CPU/Java memory; only compressed Annex-B NAL units are drained.
     */
    private void startAvcCapture(
            final int width,
            final int height,
            final int fps,
            final int bitrateBps,
            final int keyframeIntervalS,
            final boolean allowSoftware) {
        stopCapture();
        ensureDeviceAwakeForStream();
        captureRunning.set(true);
        final DisplayCapture.DisplaySnapshot snap = currentDisplay;
        captureThread = new Thread(() -> {
            AvcEncoder.StreamingSession session = null;
            try {
                session = AvcEncoder.openStreamingSession(
                        snap, width, height, fps, bitrateBps, keyframeIntervalS, allowSoftware);
                activeAvcSession = session;

                String readyJson = new JsonWriter()
                        .beginObject()
                        .key("event").value("encoder_ready")
                        .key("encoder").value(session.encoderName)
                        .key("hardware").value(session.hardware)
                        .key("tier").value(session.fallbackTier)
                        .key("capture_backend").value(session.captureBackend)
                        .key("width").value(width)
                        .key("height").value(height)
                        .endObject()
                        .toString();
                writeFrame(MSG_EVENT_JSON, 0L, 0, readyJson.getBytes(StandardCharsets.UTF_8));

                session.requestSyncFrame();

                byte[] cachedCsd = null;
                MediaCodec.BufferInfo bi = new MediaCodec.BufferInfo();
                long nextDisplayPollMs = SystemClock.uptimeMillis() + 250L;

                while (running.get() && captureRunning.get()) {
                    int idx = session.codec.dequeueOutputBuffer(bi, 50_000L);
                    if (idx >= 0) {
                        ByteBuffer buf = session.codec.getOutputBuffer(idx);
                        byte[] chunk = new byte[bi.size];
                        if (buf != null && bi.size > 0) {
                            buf.position(bi.offset);
                            buf.limit(bi.offset + bi.size);
                            buf.get(chunk);
                        }
                        session.codec.releaseOutputBuffer(idx, false);

                        if ((bi.flags & MediaCodec.BUFFER_FLAG_CODEC_CONFIG) != 0) {
                            cachedCsd = chunk;
                            continue;
                        }

                        if (bi.size > 0) {
                            boolean isKey = (bi.flags & MediaCodec.BUFFER_FLAG_KEY_FRAME) != 0
                                    || AvcEncoder.containsNalType(chunk, 5);
                            byte[] outAu = isKey
                                    ? AvcEncoder.ensureSpsPpsPrepended(chunk, cachedCsd, session.codec.getOutputFormat())
                                    : chunk;
                            long ptsUs = bi.presentationTimeUs > 0
                                    ? bi.presentationTimeUs
                                    : SystemClock.uptimeMillis() * 1000L;
                            writeFrame(MSG_VIDEO_AU, ptsUs, isKey ? FLAG_KEYFRAME : 0, outAu);
                        }
                    } else if (idx == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) {
                        cachedCsd = AvcEncoder.extractCsdFromFormat(session.codec.getOutputFormat());
                    }

                    long nowMs = SystemClock.uptimeMillis();
                    if (nowMs >= nextDisplayPollMs) {
                        nextDisplayPollMs = nowMs + 250L;
                        pollDisplayAndPowerState();
                    }
                }
            } catch (Throwable t) {
                System.err.println("rdps-helper avc capture error: " + DisplayCapture.unwrapMessage(t));
            } finally {
                activeAvcSession = null;
                if (session != null) {
                    session.close();
                }
            }
        }, "rdps-avc-stream");
        captureThread.setDaemon(true);
        captureThread.start();
    }

    private void startRgbaCapture(final int width, final int height, final int fps) {
        stopCapture();
        ensureDeviceAwakeForStream();
        captureRunning.set(true);
        final DisplayCapture.DisplaySnapshot snap = currentDisplay;
        captureThread = new Thread(() -> {
            ImageReader reader = null;
            DisplayCapture.CaptureHandle handle = null;
            try {
                reader = ImageReader.newInstance(width, height, PixelFormat.RGBA_8888, 2);
                handle = DisplayCapture.openBestCapture("rdpsd-fallback-rgba", snap, width, height, reader.getSurface());
                long intervalMs = Math.max(33L, 1000L / fps);
                byte[] tight = new byte[width * height * 4];
                long nextDisplayPollMs = SystemClock.uptimeMillis() + 250L;

                while (running.get() && captureRunning.get()) {
                    long t0 = SystemClock.uptimeMillis();
                    if (t0 >= nextDisplayPollMs) {
                        nextDisplayPollMs = t0 + 250L;
                        pollDisplayAndPowerState();
                    }
                    Image img = reader.acquireLatestImage();
                    if (img != null) {
                        try {
                            Image.Plane plane = img.getPlanes()[0];
                            ByteBuffer buf = plane.getBuffer();
                            int pixelStride = plane.getPixelStride();
                            int rowStride = plane.getRowStride();
                            int rowBytes = width * 4;

                            if (pixelStride == 4 && rowStride == rowBytes) {
                                buf.position(0);
                                buf.get(tight, 0, tight.length);
                            } else {
                                for (int y = 0; y < height; y++) {
                                    buf.position(y * rowStride);
                                    buf.get(tight, y * rowBytes, rowBytes);
                                }
                            }
                            writeFrame(MSG_VIDEO_AU, SystemClock.uptimeMillis() * 1000L, FLAG_RAW_RGBA, tight);
                        } finally {
                            img.close();
                        }
                    }
                    long elapsed = SystemClock.uptimeMillis() - t0;
                    long sleep = intervalMs - elapsed;
                    if (sleep > 5) {
                        Thread.sleep(sleep);
                    } else {
                        Thread.sleep(5);
                    }
                }
            } catch (Throwable t) {
                System.err.println("rdps-helper rgba capture error: " + DisplayCapture.unwrapMessage(t));
            } finally {
                if (handle != null) {
                    handle.close();
                }
                if (reader != null) {
                    reader.close();
                }
            }
        }, "rdps-rgba-fallback");
        captureThread.setDaemon(true);
        captureThread.start();
    }

    private void stopCapture() {
        captureRunning.set(false);
        Thread t = captureThread;
        captureThread = null;
        if (t != null) {
            try {
                t.join(1200);
            } catch (InterruptedException ignored) {
            }
        }
    }

    private static boolean isEmulatorBuild() {
        String model = Build.MODEL != null ? Build.MODEL : "";
        String fp = Build.FINGERPRINT != null ? Build.FINGERPRINT : "";
        String hw = Build.HARDWARE != null ? Build.HARDWARE : "";
        return model.contains("sdk_")
                || model.contains("Emulator")
                || model.contains("Android SDK")
                || fp.startsWith("generic")
                || hw.contains("ranchu")
                || hw.contains("goldfish");
    }

    private void wakeIfSleptMidSession() {
        long now = SystemClock.uptimeMillis();
        if (now - lastMidSessionWakeCheckMs < 600L) {
            return;
        }
        lastMidSessionWakeCheckMs = now;
        if (!DeviceStateHelper.isInteractive()) {
            DeviceStateHelper.wakeUpIfAsleep(inputBridge);
            lastKeyguardLocked = DeviceStateHelper.isKeyguardLocked();
            if (desiredScreenOff) {
                if (DeviceStateHelper.setPhysicalDisplayPowerOff(true)) {
                    screenTurnedOff = true;
                    lastScreenOffAssertMs = SystemClock.uptimeMillis();
                }
                enforceScreenOffBurstAsync();
            }
            AvcEncoder.StreamingSession s = activeAvcSession;
            if (s != null) {
                s.requestSyncFrame();
            }
        }
    }

    private void handleInput(String json) {
        if (inputBridge == null) {
            return;
        }
        String type = extractJsonString(json, "type");
        try {
            if ("mouse".equals(type)) {
                injectMouse(json);
            } else if ("key".equals(type)) {
                int keycode = extractJsonInt(json, "keycode", 0);
                boolean down = extractJsonBool(json, "down");
                int meta = extractJsonInt(json, "meta", 0);
                if (down) {
                    wakeIfSleptMidSession();
                }
                if (keycode > 0) {
                    long now = SystemClock.uptimeMillis();
                    long downTime = now;
                    if (keycode < keyDownTimes.length) {
                        if (down) {
                            keyDownTimes[keycode] = now;
                        } else if (keyDownTimes[keycode] > 0L) {
                            downTime = keyDownTimes[keycode];
                            keyDownTimes[keycode] = 0L;
                        }
                    }
                    KeyEvent ev = new KeyEvent(
                            downTime,
                            now,
                            down ? KeyEvent.ACTION_DOWN : KeyEvent.ACTION_UP,
                            keycode,
                            0,
                            meta,
                            KeyCharacterMap.VIRTUAL_KEYBOARD,
                            0,
                            KeyEvent.FLAG_FROM_SYSTEM,
                            InputDevice.SOURCE_KEYBOARD);
                    inputBridge.inject(ev);
                    if (!down
                            && desiredScreenOff
                            && lastKeyguardLocked
                            && (keycode == KeyEvent.KEYCODE_ENTER || keycode == KeyEvent.KEYCODE_NUMPAD_ENTER)) {
                        enforceScreenOffBurstAsync();
                    }
                }
            } else if ("unicode".equals(type)) {
                int cp = extractJsonInt(json, "code_unit", 0);
                if (cp > 0) {
                    String text = new String(new char[]{(char) cp});
                    KeyCharacterMap kcm = KeyCharacterMap.load(KeyCharacterMap.VIRTUAL_KEYBOARD);
                    KeyEvent[] events = kcm.getEvents(text.toCharArray());
                    if (events != null) {
                        for (KeyEvent ev : events) {
                            inputBridge.inject(ev);
                        }
                    }
                }
            } else if ("rotate".equals(type)) {
                rotateNext();
            }
        } catch (Throwable t) {
            System.err.println("rdps-helper input error: " + DisplayCapture.unwrapMessage(t));
        }
    }

    private void injectMouse(String json) throws Exception {
        String op = extractJsonString(json, "op");
        int x = extractJsonInt(json, "x", 0);
        int y = extractJsonInt(json, "y", 0);
        int buttons = extractJsonInt(json, "buttons", 0);
        int actionBtn = extractJsonInt(json, "btn", 0);
        int vscroll = extractJsonInt(json, "vscroll", 0);
        int hscroll = extractJsonInt(json, "hscroll", 0);

        if (cursorOverlay != null) {
            cursorOverlay.updatePosition(x, y, buttons != 0);
        }

        long now = SystemClock.uptimeMillis();

        if ("down".equals(op)) {
            wakeIfSleptMidSession();
            if (actionBtn == BUTTON_PRIMARY) {
                if (hovering) {
                    injectMouseMotion(now, now, MotionEvent.ACTION_HOVER_EXIT, x, y, 0, 0, 0, 0);
                    hovering = false;
                }
                touchDownTime = now;
                touchDragging = true;
                lastTouchX = x;
                lastTouchY = y;
                injectTouchMotion(touchDownTime, now, MotionEvent.ACTION_DOWN, x, y, 1.0f);
            } else if (actionBtn != 0) {
                if (hovering) {
                    injectMouseMotion(now, now, MotionEvent.ACTION_HOVER_EXIT, x, y, 0, 0, 0, 0);
                    hovering = false;
                }
                int prev = activeSecondaryButtons;
                activeSecondaryButtons |= actionBtn;
                if (prev == 0) {
                    secondaryDownTime = now;
                    // NOTE: Android 13-16 InputDispatcher strictly forbids `actionButton != 0`
                    // on ACTION_DOWN/ACTION_UP; `actionButton` is valid ONLY on ACTION_BUTTON_PRESS/RELEASE!
                    injectMouseMotion(
                            secondaryDownTime, now, MotionEvent.ACTION_DOWN, x, y, activeSecondaryButtons, 0, 0, 0);
                }
                injectMouseMotion(
                        secondaryDownTime,
                        now,
                        MotionEvent.ACTION_BUTTON_PRESS,
                        x,
                        y,
                        activeSecondaryButtons,
                        actionBtn,
                        0,
                        0);
            }
        } else if ("move".equals(op)) {
            if (touchDragging) {
                lastTouchX = x;
                lastTouchY = y;
                injectTouchMotion(touchDownTime, now, MotionEvent.ACTION_MOVE, x, y, 1.0f);
            } else if (activeSecondaryButtons != 0) {
                injectMouseMotion(
                        secondaryDownTime, now, MotionEvent.ACTION_MOVE, x, y, activeSecondaryButtons, 0, 0, 0);
            } else {
                if (!hovering) {
                    injectMouseMotion(now, now, MotionEvent.ACTION_HOVER_ENTER, x, y, 0, 0, 0, 0);
                    hovering = true;
                }
                injectMouseMotion(now, now, MotionEvent.ACTION_HOVER_MOVE, x, y, 0, 0, 0, 0);
            }
        } else if ("up".equals(op)) {
            if (actionBtn == BUTTON_PRIMARY) {
                if (touchDragging) {
                    injectTouchMotion(touchDownTime, now, MotionEvent.ACTION_UP, x, y, 0.0f);
                    touchDragging = false;
                    touchDownTime = 0L;
                    if (desiredScreenOff && lastKeyguardLocked) {
                        enforceScreenOffBurstAsync();
                    }
                }
            } else if (actionBtn != 0 && (activeSecondaryButtons & actionBtn) != 0) {
                activeSecondaryButtons &= ~actionBtn;
                injectMouseMotion(
                        secondaryDownTime,
                        now,
                        MotionEvent.ACTION_BUTTON_RELEASE,
                        x,
                        y,
                        activeSecondaryButtons,
                        actionBtn,
                        0,
                        0);
                if (activeSecondaryButtons == 0) {
                    injectMouseMotion(secondaryDownTime, now, MotionEvent.ACTION_UP, x, y, 0, 0, 0, 0);
                    secondaryDownTime = 0L;
                }
            }
        } else if ("scroll".equals(op)) {
            injectMouseMotion(
                    now, now, MotionEvent.ACTION_SCROLL, x, y, activeSecondaryButtons, 0, vscroll, hscroll);
        }
    }

    private void cancelActiveTouchIfNeeded() {
        if (touchDragging && inputBridge != null) {
            try {
                long now = SystemClock.uptimeMillis();
                injectTouchMotion(touchDownTime, now, MotionEvent.ACTION_CANCEL, lastTouchX, lastTouchY, 0.0f);
            } catch (Throwable ignored) {
            }
            touchDragging = false;
            touchDownTime = 0L;
        }
    }

    private void injectTouchMotion(
            long downTime, long eventTime, int action, int x, int y, float pressure) throws Exception {
        MotionEvent.PointerProperties[] props = new MotionEvent.PointerProperties[1];
        props[0] = new MotionEvent.PointerProperties();
        props[0].id = 0;
        props[0].toolType = MotionEvent.TOOL_TYPE_FINGER;

        MotionEvent.PointerCoords[] coords = new MotionEvent.PointerCoords[1];
        coords[0] = new MotionEvent.PointerCoords();
        coords[0].x = x;
        coords[0].y = y;
        coords[0].pressure = pressure;
        coords[0].size = 1.0f;

        MotionEvent ev = MotionEvent.obtain(
                downTime,
                eventTime,
                action,
                1,
                props,
                coords,
                0,
                0,
                1.0f,
                1.0f,
                0,
                0,
                InputDevice.SOURCE_TOUCHSCREEN,
                0);
        try {
            inputBridge.inject(ev);
        } finally {
            ev.recycle();
        }
    }

    private void injectMouseMotion(
            long downTime,
            long eventTime,
            int action,
            int x,
            int y,
            int buttonState,
            int actionButton,
            int vscroll,
            int hscroll) throws Exception {
        MotionEvent.PointerProperties[] props = new MotionEvent.PointerProperties[1];
        props[0] = new MotionEvent.PointerProperties();
        props[0].id = 0;
        props[0].toolType = MotionEvent.TOOL_TYPE_MOUSE;

        MotionEvent.PointerCoords[] coords = new MotionEvent.PointerCoords[1];
        coords[0] = new MotionEvent.PointerCoords();
        coords[0].x = x;
        coords[0].y = y;
        coords[0].pressure = buttonState != 0 ? 1.0f : 0.0f;
        coords[0].size = 1.0f;
        if (action == MotionEvent.ACTION_SCROLL) {
            coords[0].setAxisValue(MotionEvent.AXIS_VSCROLL, vscroll / 120.0f);
            coords[0].setAxisValue(MotionEvent.AXIS_HSCROLL, hscroll / 120.0f);
        }

        MotionEvent ev = MotionEvent.obtain(
                downTime,
                eventTime,
                action,
                1,
                props,
                coords,
                0,
                buttonState,
                1.0f,
                1.0f,
                0,
                0,
                InputDevice.SOURCE_MOUSE,
                0);
        try {
            if (actionButton != 0
                    && (action == MotionEvent.ACTION_BUTTON_PRESS
                            || action == MotionEvent.ACTION_BUTTON_RELEASE)) {
                try {
                    Method setActionBtn = MotionEvent.class.getDeclaredMethod("setActionButton", int.class);
                    setActionBtn.setAccessible(true);
                    setActionBtn.invoke(ev, actionButton);
                } catch (Throwable ignored) {
                }
            }
            inputBridge.inject(ev);
        } finally {
            ev.recycle();
        }
    }

    private void pollExternalDisplayRotationChange() {
        synchronized (rotationLock) {
            try {
                DisplayCapture.DisplaySnapshot latest = DisplayCapture.queryDefaultDisplay();
                DisplayCapture.DisplaySnapshot prev = currentDisplay;
                if (prev != null
                        && (latest.logicalWidth != prev.logicalWidth
                                || latest.logicalHeight != prev.logicalHeight
                                || latest.rotation != prev.rotation)) {
                    currentDisplay = latest;
                    sendDisplayInfoEvent(latest);
                }
            } catch (Throwable ignored) {
            }
        }
    }

    private void rotateNext() {
        synchronized (rotationLock) {
            try {
                DisplayCapture.DisplaySnapshot snap = DisplayCapture.queryDefaultDisplay();
                // Toggle cleanly between Portrait (ROTATION_0 = 0) and Landscape (ROTATION_90 = 1)
                int nextRot = (snap.rotation == 0 || snap.rotation == 2) ? 1 : 0;

                Object wms = DeviceStateHelper.getWindowManagerService();

                if (!rotationOverridden) {
                    initialRotation = snap.rotation;
                    initialRotationFrozen = queryIsRotationFrozen(wms);
                    rotationOverridden = true;
                }

                // 1. Force WindowManager to honor userRotation even when Launcher3 or a portrait-locked
                //    app (`screenOrientation="nosensor"`) is in the foreground.
                applyFixedToUserRotation(wms, FIXED_TO_USER_ROTATION_ENABLED);
                applyIgnoreOrientationRequest(wms, true);

                // 2. Lock Display 0 to `nextRot`.
                applyFreezeRotation(wms, nextRot);

                // 3. Wait up to 1200ms for DisplayInfo to reflect the new rotation & logical dimensions
                //    before notifying Rust to rebuild the H.264 encoder & RDPGFX surfaces.
                long deadline = SystemClock.uptimeMillis() + 1200L;
                DisplayCapture.DisplaySnapshot updated = snap;
                while (SystemClock.uptimeMillis() < deadline) {
                    Thread.sleep(40L);
                    updated = DisplayCapture.queryDefaultDisplay();
                    if (updated.rotation == nextRot || updated.logicalWidth != snap.logicalWidth) {
                        break;
                    }
                }
                currentDisplay = updated;
                sendDisplayInfoEvent(currentDisplay);
            } catch (Throwable t) {
                System.err.println("rdps-helper rotate error: " + DisplayCapture.unwrapMessage(t));
            }
        }
    }

    private void restoreRotationIfNeeded() {
        synchronized (rotationLock) {
            if (!rotationOverridden) {
                return;
            }
            rotationOverridden = false;
            try {
                Object wms = DeviceStateHelper.getWindowManagerService();
                // Restore `user_rotation` back to `initialRotation` FIRST and let DisplayRotation
                // commit Settings.System.USER_ROTATION before thawing, so subsequent apps do not
                // inherit stale ROTATION_90!
                applyFreezeRotation(wms, initialRotation);
                applyIgnoreOrientationRequest(wms, false);
                applyFixedToUserRotation(wms, FIXED_TO_USER_ROTATION_DEFAULT);
                if (!initialRotationFrozen) {
                    try {
                        Thread.sleep(60L);
                    } catch (InterruptedException ignored) {
                    }
                    applyThawRotation(wms);
                }
            } catch (Throwable ignored) {
            }
        }
    }

    private static boolean queryIsRotationFrozen(Object wms) {
        if (wms == null) {
            return false;
        }
        try {
            Method m = wms.getClass().getMethod("isDisplayRotationFrozen", int.class);
            return Boolean.TRUE.equals(m.invoke(wms, Display.DEFAULT_DISPLAY));
        } catch (Throwable ignored) {
        }
        try {
            Method m = wms.getClass().getMethod("isRotationFrozen");
            return Boolean.TRUE.equals(m.invoke(wms));
        } catch (Throwable ignored) {
        }
        return false;
    }

    private static void applyFixedToUserRotation(Object wms, int mode) {
        boolean applied = false;
        if (wms != null) {
            try {
                Method m = wms.getClass().getMethod("setFixedToUserRotation", int.class, int.class);
                m.invoke(wms, Display.DEFAULT_DISPLAY, mode);
                applied = true;
            } catch (Throwable ignored) {
            }
        }
        if (!applied) {
            String arg = mode == FIXED_TO_USER_ROTATION_ENABLED ? "enabled" : "default";
            runShellCmdQuiet(new String[]{"cmd", "window", "fixed-to-user-rotation", "-d", "0", arg});
        }
    }

    private static void applyIgnoreOrientationRequest(Object wms, boolean ignore) {
        if (wms != null) {
            try {
                Method m = wms.getClass().getMethod("setIgnoreOrientationRequest", int.class, boolean.class);
                m.invoke(wms, Display.DEFAULT_DISPLAY, ignore);
                return;
            } catch (Throwable ignored) {
            }
        }
        runShellCmdQuiet(new String[]{"cmd", "window", "set-ignore-orientation-request", "-d", "0", ignore ? "true" : "false"});
    }

    private static void applyFreezeRotation(Object wms, int rotation) {
        if (wms != null) {
            try {
                Method m = wms.getClass().getMethod("freezeDisplayRotation", int.class, int.class, String.class);
                m.invoke(wms, Display.DEFAULT_DISPLAY, rotation, "rdps-helper");
                return;
            } catch (Throwable ignored) {
            }
            try {
                Method m = wms.getClass().getMethod("freezeDisplayRotation", int.class, int.class);
                m.invoke(wms, Display.DEFAULT_DISPLAY, rotation);
                return;
            } catch (Throwable ignored) {
            }
            try {
                Method m = wms.getClass().getMethod("freezeRotation", int.class, String.class);
                m.invoke(wms, rotation, "rdps-helper");
                return;
            } catch (Throwable ignored) {
            }
            try {
                Method m = wms.getClass().getMethod("freezeRotation", int.class);
                m.invoke(wms, rotation);
                return;
            } catch (Throwable ignored) {
            }
        }
        runShellCmdQuiet(new String[]{"cmd", "window", "user-rotation", "-d", "0", "lock", Integer.toString(rotation)});
    }

    private static void applyThawRotation(Object wms) {
        if (wms != null) {
            try {
                Method m = wms.getClass().getMethod("thawDisplayRotation", int.class, String.class);
                m.invoke(wms, Display.DEFAULT_DISPLAY, "rdps-helper");
                return;
            } catch (Throwable ignored) {
            }
            try {
                Method m = wms.getClass().getMethod("thawDisplayRotation", int.class);
                m.invoke(wms, Display.DEFAULT_DISPLAY);
                return;
            } catch (Throwable ignored) {
            }
            try {
                Method m = wms.getClass().getMethod("thawRotation", String.class);
                m.invoke(wms, "rdps-helper");
                return;
            } catch (Throwable ignored) {
            }
            try {
                Method m = wms.getClass().getMethod("thawRotation");
                m.invoke(wms);
                return;
            } catch (Throwable ignored) {
            }
        }
        runShellCmdQuiet(new String[]{"cmd", "window", "user-rotation", "-d", "0", "free"});
    }

    private static void runShellCmdQuiet(String[] cmd) {
        try {
            Process p = Runtime.getRuntime().exec(cmd);
            p.waitFor();
        } catch (Throwable ignored) {
        }
    }

    private void writeFrame(short msgType, long ptsUs, int flags, byte[] payload) throws Exception {
        writeFrame(msgType, ptsUs, flags, payload, payload.length);
    }

    private void writeFrame(short msgType, long ptsUs, int flags, byte[] payload, int len) throws Exception {
        ByteBuffer hdr = ByteBuffer.allocate(24).order(ByteOrder.LITTLE_ENDIAN);
        hdr.putInt(IPC_MAGIC);
        hdr.putShort(IPC_VERSION);
        hdr.putShort(msgType);
        hdr.putLong(ptsUs);
        hdr.putInt(flags);
        hdr.putInt(len);
        synchronized (writeLock) {
            out.write(hdr.array());
            if (len > 0) {
                out.write(payload, 0, len);
            }
            out.flush();
        }
    }

    private static void readFully(InputStream in, byte[] buf, int off, int len) throws Exception {
        int readTotal = 0;
        while (readTotal < len) {
            int n = in.read(buf, off + readTotal, len - readTotal);
            if (n < 0) {
                throw new EOFException("unexpected EOF on helper IPC stream");
            }
            readTotal += n;
        }
    }

    private static String extractJsonStringFull(String json, String key) {
        try {
            JSONObject obj = new JSONObject(json);
            if (!obj.has(key) || obj.isNull(key)) {
                return null;
            }
            return obj.getString(key);
        } catch (Throwable ignored) {
            return null;
        }
    }

    private static String extractJsonString(String json, String key) {
        String needle = "\"" + key + "\":\"";
        int idx = json.indexOf(needle);
        if (idx < 0) {
            return "";
        }
        int start = idx + needle.length();
        int end = json.indexOf('"', start);
        return end > start ? json.substring(start, end) : "";
    }

    private static int extractJsonInt(String json, String key, int def) {
        String needle = "\"" + key + "\":";
        int idx = json.indexOf(needle);
        if (idx < 0) {
            return def;
        }
        int i = idx + needle.length();
        while (i < json.length() && json.charAt(i) == ' ') {
            i++;
        }
        int start = i;
        if (i < json.length() && json.charAt(i) == '-') {
            i++;
        }
        while (i < json.length() && Character.isDigit(json.charAt(i))) {
            i++;
        }
        if (i == start) {
            return def;
        }
        try {
            return Integer.parseInt(json.substring(start, i));
        } catch (NumberFormatException e) {
            return def;
        }
    }

    private static boolean extractJsonBool(String json, String key) {
        String needle = "\"" + key + "\":";
        int idx = json.indexOf(needle);
        if (idx < 0) {
            return false;
        }
        int i = idx + needle.length();
        while (i < json.length() && json.charAt(i) == ' ') {
            i++;
        }
        return json.startsWith("true", i);
    }
}
