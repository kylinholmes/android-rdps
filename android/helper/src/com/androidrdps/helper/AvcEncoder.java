package com.androidrdps.helper;

import android.media.MediaCodec;
import android.media.MediaCodecInfo;
import android.media.MediaCodecList;
import android.media.MediaFormat;
import android.os.Build;
import android.os.Bundle;
import android.view.Surface;

import java.nio.ByteBuffer;
import java.util.ArrayList;
import java.util.List;

public final class AvcEncoder {
    private static final String MIME_AVC = MediaFormat.MIMETYPE_VIDEO_AVC;

    private AvcEncoder() {}

    public static final class CodecSummary {
        public final String name;
        public final boolean hardware;
        public final int widthAlignment;
        public final int heightAlignment;
        public final boolean supportsSurfaceInput;

        public CodecSummary(
                String name,
                boolean hardware,
                int widthAlignment,
                int heightAlignment,
                boolean supportsSurfaceInput) {
            this.name = name;
            this.hardware = hardware;
            this.widthAlignment = widthAlignment;
            this.heightAlignment = heightAlignment;
            this.supportsSurfaceInput = supportsSurfaceInput;
        }
    }

    public static final class LiveTestResult {
        public boolean ok;
        public String encoderName;
        public String fallbackTier;
        public String captureBackend;
        public int encodedWidth;
        public int encodedHeight;
        public int framesCaptured;
        public boolean idrReceived;
        public boolean spsPpsPrepended;
        public int firstIdrBytes;
        public long firstIdrLatencyMs;
        public String detail;
    }

    public static final class StreamingSession implements AutoCloseable {
        public final MediaCodec codec;
        public final Surface inputSurface;
        public final DisplayCapture.CaptureHandle capture;
        public final String encoderName;
        public final boolean hardware;
        public final String fallbackTier;
        public final String captureBackend;
        public final int width;
        public final int height;

        public StreamingSession(
                MediaCodec codec,
                Surface inputSurface,
                DisplayCapture.CaptureHandle capture,
                String encoderName,
                boolean hardware,
                String fallbackTier,
                String captureBackend,
                int width,
                int height) {
            this.codec = codec;
            this.inputSurface = inputSurface;
            this.capture = capture;
            this.encoderName = encoderName;
            this.hardware = hardware;
            this.fallbackTier = fallbackTier;
            this.captureBackend = captureBackend;
            this.width = width;
            this.height = height;
        }

        public void requestSyncFrame() {
            try {
                Bundle params = new Bundle();
                params.putInt(MediaCodec.PARAMETER_KEY_REQUEST_SYNC_FRAME, 0);
                codec.setParameters(params);
            } catch (Throwable ignored) {
            }
        }

        public void updateBitrate(int requestedBps) {
            try {
                int clamped = clampBitrateForCodec(codec, Math.max(200_000, requestedBps));
                Bundle params = new Bundle();
                params.putInt(MediaCodec.PARAMETER_KEY_VIDEO_BITRATE, clamped);
                codec.setParameters(params);
            } catch (Throwable ignored) {
            }
        }

        @Override
        public void close() {
            try {
                capture.close();
            } catch (Throwable ignored) {
            }
            try {
                codec.stop();
            } catch (Throwable ignored) {
            }
            try {
                codec.release();
            } catch (Throwable ignored) {
            }
            try {
                inputSurface.release();
            } catch (Throwable ignored) {
            }
        }
    }

    public static int[] queryPreferredAlignment(boolean allowSoftware) {
        List<CodecSummary> encoders = listAvcEncoders();
        CodecSummary chosen = null;
        boolean hasHw = false;
        for (CodecSummary c : encoders) {
            if (c.supportsSurfaceInput && c.hardware) {
                chosen = c;
                hasHw = true;
                break;
            }
        }
        if (chosen == null && allowSoftware) {
            for (CodecSummary c : encoders) {
                if (c.supportsSurfaceInput) {
                    chosen = c;
                    break;
                }
            }
        }
        int alignW = chosen != null ? lcm(Math.max(1, chosen.widthAlignment), 16) : 16;
        int alignH = chosen != null ? lcm(Math.max(1, chosen.heightAlignment), 16) : 16;
        return new int[]{alignW, alignH, hasHw ? 1 : 0};
    }

    public static StreamingSession openStreamingSession(
            DisplayCapture.DisplaySnapshot snap,
            int width,
            int height,
            int fps,
            int bitrateBps,
            int iFrameIntervalSec,
            boolean allowSoftware) throws Exception {
        List<CodecSummary> encoders = listAvcEncoders();
        List<CodecSummary> candidates = new ArrayList<>();
        for (CodecSummary c : encoders) {
            if (c.supportsSurfaceInput && c.hardware) {
                candidates.add(c);
            }
        }
        if (allowSoftware) {
            for (CodecSummary c : encoders) {
                if (c.supportsSurfaceInput && !c.hardware) {
                    candidates.add(c);
                }
            }
        }
        if (candidates.isEmpty()) {
            throw new IllegalStateException("no eligible Surface-input video/avc encoder available");
        }

        int[] hwTiers = new int[]{0, 1, 2};
        int[] swTiers = new int[]{2, 1, 0};
        String[] tierNames = new String[]{"tier1_lowlatency_cbr", "tier2_standard_cbr", "tier3_standard_vbr"};
        StringBuilder errors = new StringBuilder();

        for (CodecSummary candidate : candidates) {
            int[] tierOrder = candidate.hardware ? hwTiers : swTiers;
            for (int tier : tierOrder) {
                MediaCodec codec = null;
                Surface inputSurface = null;
                DisplayCapture.CaptureHandle capture = null;
                try {
                    codec = MediaCodec.createByCodecName(candidate.name);
                    int clampedBitrate = clampBitrateForCodec(codec, Math.max(200_000, bitrateBps));
                    MediaFormat fmt = buildFormat(
                            width,
                            height,
                            Math.max(1, Math.min(120, fps)),
                            clampedBitrate,
                            Math.max(1, iFrameIntervalSec),
                            tier);
                    codec.configure(fmt, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE);
                    inputSurface = codec.createInputSurface();
                    codec.start();
                    capture = DisplayCapture.openBestCapture(
                            "rdpsd-egfx-avc420", snap, width, height, inputSurface);
                    return new StreamingSession(
                            codec,
                            inputSurface,
                            capture,
                            candidate.name,
                            candidate.hardware,
                            tierNames[tier],
                            capture.backendName(),
                            width,
                            height);
                } catch (Throwable t) {
                    if (capture != null) {
                        try {
                            capture.close();
                        } catch (Throwable ignored) {
                        }
                    }
                    if (codec != null) {
                        try {
                            codec.stop();
                        } catch (Throwable ignored) {
                        }
                        try {
                            codec.release();
                        } catch (Throwable ignored) {
                        }
                    }
                    if (inputSurface != null) {
                        try {
                            inputSurface.release();
                        } catch (Throwable ignored) {
                        }
                    }
                    if (errors.length() > 0) {
                        errors.append(" | ");
                    }
                    errors.append(candidate.name)
                            .append('[')
                            .append(tierNames[tier])
                            .append("]: ")
                            .append(DisplayCapture.unwrapMessage(t));
                }
            }
        }

        throw new IllegalStateException("all AVC Surface encoders failed: " + errors);
    }

    public static List<CodecSummary> listAvcEncoders() {
        List<CodecSummary> out = new ArrayList<>();
        MediaCodecList list = new MediaCodecList(MediaCodecList.REGULAR_CODECS);
        for (MediaCodecInfo info : list.getCodecInfos()) {
            if (!info.isEncoder()) {
                continue;
            }
            boolean matchesAvc = false;
            for (String type : info.getSupportedTypes()) {
                if (MIME_AVC.equalsIgnoreCase(type)) {
                    matchesAvc = true;
                    break;
                }
            }
            if (!matchesAvc) {
                continue;
            }
            try {
                MediaCodecInfo.CodecCapabilities caps = info.getCapabilitiesForType(MIME_AVC);
                boolean surfaceOk = false;
                for (int cf : caps.colorFormats) {
                    if (cf == MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface) {
                        surfaceOk = true;
                        break;
                    }
                }
                MediaCodecInfo.VideoCapabilities vcaps = caps.getVideoCapabilities();
                int wAlign = vcaps != null ? vcaps.getWidthAlignment() : 16;
                int hAlign = vcaps != null ? vcaps.getHeightAlignment() : 16;
                boolean hw = isHardwareCodec(info);
                out.add(new CodecSummary(info.getName(), hw, wAlign, hAlign, surfaceOk));
            } catch (Throwable ignored) {
            }
        }
        return out;
    }

    private static boolean isHardwareCodec(MediaCodecInfo info) {
        if (Build.VERSION.SDK_INT >= 29) {
            return info.isHardwareAccelerated() && !info.isSoftwareOnly();
        }
        String lower = info.getName().toLowerCase();
        return !lower.startsWith("omx.google.")
                && !lower.startsWith("c2.android.")
                && !lower.contains(".sw.");
    }

    public static LiveTestResult runLiveProbe(
            DisplayCapture.DisplaySnapshot snap,
            List<CodecSummary> encoders,
            boolean allowSoftware) {
        LiveTestResult res = new LiveTestResult();

        List<CodecSummary> candidates = new ArrayList<>();
        for (CodecSummary c : encoders) {
            if (c.supportsSurfaceInput && c.hardware) {
                candidates.add(c);
            }
        }
        if (allowSoftware) {
            for (CodecSummary c : encoders) {
                if (c.supportsSurfaceInput && !c.hardware) {
                    candidates.add(c);
                }
            }
        }

        if (candidates.isEmpty()) {
            res.ok = false;
            res.detail = "no eligible Surface-input video/avc encoder found";
            return res;
        }

        StringBuilder errors = new StringBuilder();
        for (CodecSummary candidate : candidates) {
            int alignW = lcm(Math.max(1, candidate.widthAlignment), 16);
            int alignH = lcm(Math.max(1, candidate.heightAlignment), 16);
            int[] target = computeAlignedSize(snap.logicalWidth, snap.logicalHeight, 1280, alignW, alignH);

            String[] tierNames = new String[]{"tier1_lowlatency_cbr", "tier2_standard_cbr", "tier3_standard_vbr"};
            for (int tier = 0; tier < tierNames.length; tier++) {
                MediaCodec codec = null;
                Surface inputSurface = null;
                DisplayCapture.CaptureHandle capture = null;
                try {
                    long startMs = System.currentTimeMillis();
                    codec = MediaCodec.createByCodecName(candidate.name);
                    MediaFormat fmt = buildFormat(target[0], target[1], 30, 4_000_000, 2, tier);
                    codec.configure(fmt, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE);
                    inputSurface = codec.createInputSurface();
                    codec.start();

                    capture = DisplayCapture.openBestCapture(
                            "rdpsd-live-probe", snap, target[0], target[1], inputSurface);

                    byte[] cachedCsd = null;
                    MediaCodec.BufferInfo bi = new MediaCodec.BufferInfo();
                    long deadline = System.currentTimeMillis() + 3000;

                    while (System.currentTimeMillis() < deadline) {
                        int idx = codec.dequeueOutputBuffer(bi, 100_000);
                        if (idx >= 0) {
                            ByteBuffer buf = codec.getOutputBuffer(idx);
                            byte[] chunk = new byte[bi.size];
                            if (buf != null && bi.size > 0) {
                                buf.position(bi.offset);
                                buf.limit(bi.offset + bi.size);
                                buf.get(chunk);
                            }
                            codec.releaseOutputBuffer(idx, false);

                            if ((bi.flags & MediaCodec.BUFFER_FLAG_CODEC_CONFIG) != 0) {
                                cachedCsd = chunk;
                                continue;
                            }

                            if (bi.size > 0) {
                                res.framesCaptured++;
                                boolean isKey = (bi.flags & MediaCodec.BUFFER_FLAG_KEY_FRAME) != 0
                                        || containsNalType(chunk, 5);
                                if (isKey && !res.idrReceived) {
                                    byte[] finalAu = ensureSpsPpsPrepended(chunk, cachedCsd, codec.getOutputFormat());
                                    res.idrReceived = true;
                                    res.spsPpsPrepended = containsNalType(finalAu, 7)
                                            && containsNalType(finalAu, 8)
                                            && containsNalType(finalAu, 5);
                                    res.firstIdrBytes = finalAu.length;
                                    res.firstIdrLatencyMs = System.currentTimeMillis() - startMs;
                                    break;
                                }
                            }
                        } else if (idx == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) {
                            cachedCsd = extractCsdFromFormat(codec.getOutputFormat());
                        }
                    }

                    res.encoderName = candidate.name;
                    res.fallbackTier = tierNames[tier];
                    res.captureBackend = capture.backendName();
                    res.encodedWidth = target[0];
                    res.encodedHeight = target[1];
                    res.ok = res.idrReceived && res.spsPpsPrepended;
                    res.detail = res.ok
                            ? "zero-copy VirtualDisplay -> Surface -> MediaCodec produced valid Annex-B IDR with SPS/PPS"
                            : "codec started but did not produce complete IDR within 3000ms";
                    return res;
                } catch (Throwable t) {
                    if (errors.length() > 0) {
                        errors.append(" | ");
                    }
                    errors.append(candidate.name)
                            .append('[')
                            .append(tierNames[tier])
                            .append("]: ")
                            .append(DisplayCapture.unwrapMessage(t));
                } finally {
                    if (capture != null) {
                        capture.close();
                    }
                    if (codec != null) {
                        try {
                            codec.stop();
                        } catch (Throwable ignored) {
                        }
                        try {
                            codec.release();
                        } catch (Throwable ignored) {
                        }
                    }
                    if (inputSurface != null) {
                        try {
                            inputSurface.release();
                        } catch (Throwable ignored) {
                        }
                    }
                }
            }
        }

        res.ok = false;
        res.detail = errors.toString();
        return res;
    }

    private static int clampBitrateForCodec(MediaCodec codec, int requestedBps) {
        try {
            MediaCodecInfo.CodecCapabilities caps = codec.getCodecInfo().getCapabilitiesForType(MIME_AVC);
            MediaCodecInfo.VideoCapabilities vc = caps != null ? caps.getVideoCapabilities() : null;
            if (vc != null && vc.getBitrateRange() != null) {
                return vc.getBitrateRange().clamp(requestedBps);
            }
        } catch (Throwable ignored) {
        }
        return requestedBps;
    }

    private static MediaFormat buildFormat(int w, int h, int fps, int bitrate, int iFrameIntervalSec, int tier) {
        MediaFormat fmt = MediaFormat.createVideoFormat(MIME_AVC, w, h);
        fmt.setInteger(
                MediaFormat.KEY_COLOR_FORMAT,
                MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface);
        fmt.setInteger(MediaFormat.KEY_BIT_RATE, bitrate);
        fmt.setInteger(MediaFormat.KEY_FRAME_RATE, fps);
        fmt.setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, iFrameIntervalSec);
        fmt.setLong(MediaFormat.KEY_REPEAT_PREVIOUS_FRAME_AFTER, 100_000L);
        fmt.setInteger(MediaFormat.KEY_MAX_B_FRAMES, 0);

        if (tier == 0) {
            fmt.setInteger(
                    MediaFormat.KEY_BITRATE_MODE,
                    MediaCodecInfo.EncoderCapabilities.BITRATE_MODE_CBR);
            if (Build.VERSION.SDK_INT >= 30) {
                fmt.setInteger(MediaFormat.KEY_LOW_LATENCY, 1);
            }
            fmt.setInteger(MediaFormat.KEY_PRIORITY, 0);
        } else if (tier == 1) {
            fmt.setInteger(
                    MediaFormat.KEY_BITRATE_MODE,
                    MediaCodecInfo.EncoderCapabilities.BITRATE_MODE_CBR);
        } else {
            fmt.setInteger(
                    MediaFormat.KEY_BITRATE_MODE,
                    MediaCodecInfo.EncoderCapabilities.BITRATE_MODE_VBR);
        }
        return fmt;
    }

    static byte[] extractCsdFromFormat(MediaFormat fmt) {
        if (fmt == null) {
            return null;
        }
        ByteBuffer csd0 = fmt.getByteBuffer("csd-0");
        ByteBuffer csd1 = fmt.getByteBuffer("csd-1");
        if (csd0 == null) {
            return null;
        }
        ByteBuffer d0 = csd0.duplicate();
        byte[] b0 = new byte[d0.remaining()];
        d0.get(b0);
        if (csd1 == null) {
            return b0;
        }
        ByteBuffer d1 = csd1.duplicate();
        byte[] b1 = new byte[d1.remaining()];
        d1.get(b1);
        byte[] combined = new byte[b0.length + b1.length];
        System.arraycopy(b0, 0, combined, 0, b0.length);
        System.arraycopy(b1, 0, combined, b0.length, b1.length);
        return combined;
    }

    static byte[] ensureSpsPpsPrepended(byte[] au, byte[] cachedCsd, MediaFormat fmt) {
        if (containsNalType(au, 7) && containsNalType(au, 8)) {
            return au;
        }
        byte[] csd = cachedCsd != null ? cachedCsd : extractCsdFromFormat(fmt);
        if (csd == null || csd.length == 0) {
            return au;
        }
        byte[] merged = new byte[csd.length + au.length];
        System.arraycopy(csd, 0, merged, 0, csd.length);
        System.arraycopy(au, 0, merged, csd.length, au.length);
        return merged;
    }

    static boolean containsNalType(byte[] data, int targetNalType) {
        for (int i = 0; i + 3 < data.length; i++) {
            int nalOff = -1;
            if (data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1) {
                nalOff = i + 3;
            } else if (i + 4 < data.length
                    && data[i] == 0
                    && data[i + 1] == 0
                    && data[i + 2] == 0
                    && data[i + 3] == 1) {
                nalOff = i + 4;
            }
            if (nalOff >= 0 && nalOff < data.length) {
                if ((data[nalOff] & 0x1f) == targetNalType) {
                    return true;
                }
                i = nalOff;
            }
        }
        return false;
    }

    private static int gcd(int a, int b) {
        while (b != 0) {
            int t = b;
            b = a % b;
            a = t;
        }
        return Math.max(1, a);
    }

    static int lcm(int a, int b) {
        return (a / gcd(a, b)) * b;
    }

    private static int[] computeAlignedSize(int lw, int lh, int maxEdge, int alignW, int alignH) {
        double scale = 1.0;
        int longEdge = Math.max(lw, lh);
        if (longEdge > maxEdge) {
            scale = (double) maxEdge / (double) longEdge;
        }
        int rw = Math.max(alignW, ((int) Math.round(lw * scale) / alignW) * alignW);
        int rh = Math.max(alignH, ((int) Math.round(lh * scale) / alignH) * alignH);
        return new int[]{rw, rh};
    }
}
