package com.androidrdps.helper;

import android.content.Context;
import android.content.ContextWrapper;
import android.media.AudioAttributes;
import android.media.AudioFormat;
import android.media.AudioRecord;
import android.media.MediaRecorder;
import android.os.Build;
import android.os.Looper;
import android.os.Process;
import android.os.SystemClock;

import java.lang.reflect.Method;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * Captures Android system playback audio ({@code MediaRecorder.AudioSource.REMOTE_SUBMIX}) into
 * 20ms signed 16-bit little-endian stereo PCM frames for zero-latency RDP {@code RDPSND} streaming.
 *
 * <p>Works under both Shizuku/ADB non-root ({@code uid=2000 shell}, package {@code com.android.shell})
 * and Root ({@code uid=0}) across Android 11–17+ by supplying a lightweight {@link FakeShellContext}
 * with valid {@code AttributionSource} so {@code AudioFlinger} does not require {@code ActivityThread}.
 */
public final class AudioCapture implements AutoCloseable {
    public interface Callback {
        void onPcmFrame(long ptsUs, byte[] pcm, int length);
    }

    private static final int SILENCE_TAIL_FRAMES = 10; // ~200ms tail before suppressing zero PCM

    private final int sampleRate;
    private final int channels;
    private final Callback callback;
    private final AtomicBoolean running = new AtomicBoolean(false);

    private volatile AudioRecord activeRecord;
    private Thread captureThread;

    public AudioCapture(int sampleRate, int channels, Callback callback) {
        this.sampleRate = sampleRate > 0 ? sampleRate : 48000;
        this.channels = channels == 1 ? 1 : 2;
        this.callback = callback;
    }

    public void start() {
        if (!running.compareAndSet(false, true)) {
            return;
        }
        captureThread = new Thread(this::runLoop, "rdps-audio-capture");
        captureThread.setDaemon(true);
        captureThread.start();
    }

    private void runLoop() {
        try {
            if (Looper.myLooper() == null) {
                Looper.prepare();
            }
        } catch (Throwable ignored) {
        }
        try {
            Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_AUDIO);
        } catch (Throwable ignored) {
        }

        final int channelMask = channels == 1
                ? AudioFormat.CHANNEL_IN_MONO
                : AudioFormat.CHANNEL_IN_STEREO;
        final int bytesPerFrame = channels * 2; // 16-bit PCM
        final int chunkBytes = (sampleRate / 50) * bytesPerFrame; // exact 20ms chunk
        final int minBuf = AudioRecord.getMinBufferSize(
                sampleRate, channelMask, AudioFormat.ENCODING_PCM_16BIT);
        final int bufSize = Math.max(Math.max(minBuf, chunkBytes) * 2, chunkBytes * 4);

        AudioRecord record = null;
        try {
            record = createBestAudioRecord(sampleRate, channelMask, bufSize);
            if (record == null || record.getState() != AudioRecord.STATE_INITIALIZED) {
                System.err.println("rdps-helper audio capture unavailable (REMOTE_SUBMIX not initialized)");
                return;
            }
            activeRecord = record;
            record.startRecording();

            byte[] chunk = new byte[chunkBytes];
            int silentRun = SILENCE_TAIL_FRAMES; // start muted until first non-zero audio sample

            while (running.get()) {
                int filled = 0;
                while (filled < chunkBytes && running.get()) {
                    int n = record.read(chunk, filled, chunkBytes - filled);
                    if (n < 0) {
                        System.err.println("rdps-helper AudioRecord.read error: " + n);
                        return;
                    }
                    if (n == 0) {
                        Thread.sleep(5L);
                        continue;
                    }
                    filled += n;
                }
                if (!running.get() || filled <= 0) {
                    break;
                }

                if (isAllZero(chunk, filled)) {
                    if (silentRun < SILENCE_TAIL_FRAMES) {
                        silentRun++;
                        callback.onPcmFrame(SystemClock.uptimeMillis() * 1000L, chunk, filled);
                    }
                } else {
                    silentRun = 0;
                    callback.onPcmFrame(SystemClock.uptimeMillis() * 1000L, chunk, filled);
                }
            }
        } catch (Throwable t) {
            if (running.get()) {
                System.err.println("rdps-helper audio capture error: " + DisplayCapture.unwrapMessage(t));
            }
        } finally {
            activeRecord = null;
            if (record != null) {
                try {
                    record.stop();
                } catch (Throwable ignored) {
                }
                try {
                    record.release();
                } catch (Throwable ignored) {
                }
            }
        }
    }

    private static boolean isAllZero(byte[] buf, int len) {
        for (int i = 0; i < len; i++) {
            if (buf[i] != 0) {
                return false;
            }
        }
        return true;
    }

    private static AudioRecord createBestAudioRecord(int sampleRate, int channelMask, int bufSize) {
        String[] candidatePkgs = Process.myUid() == 0
                ? new String[]{"root", "com.android.shell", "android"}
                : new String[]{"com.android.shell"};

        AudioFormat format = new AudioFormat.Builder()
                .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                .setSampleRate(sampleRate)
                .setChannelMask(channelMask)
                .build();

        Throwable lastErr = null;
        for (String pkg : candidatePkgs) {
            // Tier 1 (Android 12-17+): AudioRecord.Builder + FakeShellContext + REMOTE_SUBMIX
            try {
                AudioRecord.Builder builder = new AudioRecord.Builder()
                        .setAudioSource(MediaRecorder.AudioSource.REMOTE_SUBMIX)
                        .setAudioFormat(format)
                        .setBufferSizeInBytes(bufSize);
                attachFakeContextIfSupported(builder, pkg);
                AudioRecord rec = builder.build();
                if (rec.getState() == AudioRecord.STATE_INITIALIZED) {
                    return rec;
                }
                rec.release();
            } catch (Throwable t) {
                lastErr = t;
            }

            // Tier 2 (OEM ROMs requiring explicit internal capture preset AudioAttributes)
            try {
                AudioAttributes.Builder ab = new AudioAttributes.Builder();
                Method setPreset = AudioAttributes.Builder.class.getDeclaredMethod(
                        "setInternalCapturePreset", int.class);
                setPreset.setAccessible(true);
                setPreset.invoke(ab, MediaRecorder.AudioSource.REMOTE_SUBMIX);
                AudioAttributes attrs = ab.build();

                AudioRecord.Builder builder = new AudioRecord.Builder()
                        .setAudioFormat(format)
                        .setBufferSizeInBytes(bufSize);
                Method setAttrs = AudioRecord.Builder.class.getDeclaredMethod(
                        "setAudioAttributes", AudioAttributes.class);
                setAttrs.setAccessible(true);
                setAttrs.invoke(builder, attrs);
                attachFakeContextIfSupported(builder, pkg);
                AudioRecord rec = builder.build();
                if (rec.getState() == AudioRecord.STATE_INITIALIZED) {
                    return rec;
                }
                rec.release();
            } catch (Throwable t) {
                lastErr = t;
            }
        }

        // Tier 3 (Android 11 / API 30 fallback)
        try {
            AudioRecord rec = new AudioRecord(
                    MediaRecorder.AudioSource.REMOTE_SUBMIX,
                    sampleRate,
                    channelMask,
                    AudioFormat.ENCODING_PCM_16BIT,
                    bufSize);
            if (rec.getState() == AudioRecord.STATE_INITIALIZED) {
                return rec;
            }
            rec.release();
        } catch (Throwable t) {
            lastErr = t;
        }

        if (lastErr != null) {
            System.err.println("rdps-helper AudioRecord init failed: " + DisplayCapture.unwrapMessage(lastErr));
        }
        return null;
    }

    private static void attachFakeContextIfSupported(AudioRecord.Builder builder, String pkg) {
        if (Build.VERSION.SDK_INT < 31) {
            return;
        }
        try {
            Context fakeCtx = new FakeShellContext(pkg);
            Method setContext = AudioRecord.Builder.class.getMethod("setContext", Context.class);
            setContext.invoke(builder, fakeCtx);
        } catch (Throwable ignored) {
        }
    }

    /**
     * Minimal {@link ContextWrapper} supplying package & {@code AttributionSource} identity to
     * {@link AudioRecord.Builder#setContext(Context)} inside standalone {@code app_process}.
     */
    private static final class FakeShellContext extends ContextWrapper {
        private final String pkg;

        FakeShellContext(String pkg) {
            super(null);
            this.pkg = pkg;
        }

        @Override
        public String getPackageName() {
            return pkg;
        }

        @Override
        public String getOpPackageName() {
            return pkg;
        }

        @Override
        public String getAttributionTag() {
            return null;
        }

        @Override
        public Context getApplicationContext() {
            return this;
        }

        public int getDeviceId() {
            return 0; // Context.DEVICE_ID_DEFAULT
        }

        @Override
        public Object getSystemService(String name) {
            return null;
        }

        @Override
        public String getSystemServiceName(Class<?> serviceClass) {
            return null;
        }

        @Override
        public android.content.pm.ApplicationInfo getApplicationInfo() {
            return null;
        }

        @Override
        public android.content.ContentResolver getContentResolver() {
            return null;
        }

        @Override
        public android.content.res.Resources getResources() {
            return null;
        }

        @Override
        public android.content.AttributionSource getAttributionSource() {
            if (Build.VERSION.SDK_INT >= 31) {
                android.content.AttributionSource.Builder b =
                        new android.content.AttributionSource.Builder(Process.myUid())
                                .setPackageName(pkg);
                try {
                    Method setPid = b.getClass().getMethod("setPid", int.class);
                    setPid.invoke(b, Process.myPid());
                } catch (Throwable ignored) {
                }
                return b.build();
            }
            return super.getAttributionSource();
        }
    }

    @Override
    public void close() {
        running.set(false);
        AudioRecord rec = activeRecord;
        if (rec != null) {
            try {
                rec.stop();
            } catch (Throwable ignored) {
            }
        }
        Thread t = captureThread;
        captureThread = null;
        if (t != null) {
            t.interrupt();
            try {
                t.join(600);
            } catch (InterruptedException ignored) {
            }
        }
    }
}
