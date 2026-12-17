package com.androidrdps.helper;

import android.os.Build;
import android.os.Looper;
import android.os.Process;

import java.io.BufferedOutputStream;
import java.io.FileDescriptor;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.util.List;

public final class Main {
    private Main() {}

    public static void main(String[] args) {
        boolean probeMode = false;
        boolean sessionMode = false;
        boolean stdioMode = false;
        boolean allowSoftwareEncoder = false;
        String socketPath = null;

        for (int i = 0; i < args.length; i++) {
            String arg = args[i];
            if ("--probe".equals(arg)) {
                probeMode = true;
            } else if ("--session".equals(arg)) {
                sessionMode = true;
            } else if ("--stdio".equals(arg)) {
                stdioMode = true;
            } else if ("--allow-sw".equals(arg)) {
                allowSoftwareEncoder = true;
            } else if ("--socket".equals(arg) && i + 1 < args.length) {
                socketPath = args[++i];
            }
        }

        FileInputStream stdioIn = null;
        BufferedOutputStream stdioOut = null;
        if (sessionMode && stdioMode) {
            stdioIn = new FileInputStream(FileDescriptor.in);
            stdioOut = new BufferedOutputStream(new FileOutputStream(FileDescriptor.out), 65536);
            // Redirect System.out to stderr so incidental framework prints never pollute binary IPC on FD 1.
            System.setOut(System.err);
        }

        if (Looper.getMainLooper() == null) {
            Looper.prepareMainLooper();
        }

        boolean exempted = HiddenApiBypass.exemptAll();

        if (probeMode) {
            runProbe(exempted, allowSoftwareEncoder);
            return;
        }

        if (sessionMode && stdioMode && stdioIn != null && stdioOut != null) {
            try {
                new SessionWorker().runStreams(stdioIn, stdioOut);
            } catch (Throwable t) {
                System.err.println("rdps-helper session failed: " + DisplayCapture.unwrapMessage(t));
                System.exit(1);
            }
            return;
        }

        if (sessionMode && socketPath != null) {
            try {
                new SessionWorker().run(socketPath);
            } catch (Throwable t) {
                System.err.println("rdps-helper session failed: " + DisplayCapture.unwrapMessage(t));
                System.exit(1);
            }
            return;
        }

        System.err.println("rdps-helper: expected --probe or --session (--stdio | --socket <path>)");
        System.exit(2);
    }

    private static void runProbe(boolean exempted, boolean allowSoftwareEncoder) {
        int uid = Process.myUid();
        int sdkInt = Build.VERSION.SDK_INT;

        DisplayCapture.DisplaySnapshot display = null;
        String displayErr = null;
        try {
            display = DisplayCapture.queryDefaultDisplay();
        } catch (Throwable t) {
            displayErr = DisplayCapture.unwrapMessage(t);
        }

        DisplayCapture.ProbeOutcome dmOutcome;
        DisplayCapture.ProbeOutcome scOutcome;
        if (display != null) {
            dmOutcome = DisplayCapture.probeDisplayManager(320, 640);
            scOutcome = DisplayCapture.probeSurfaceControl(display, 320, 640);
        } else {
            String msg = "skipped because DisplayInfo query failed: " + displayErr;
            dmOutcome = new DisplayCapture.ProbeOutcome(false, msg);
            scOutcome = new DisplayCapture.ProbeOutcome(false, msg);
        }

        String recommendedCapture = null;
        if (dmOutcome.available) {
            recommendedCapture = "DisplayManager";
        } else if (scOutcome.available) {
            recommendedCapture = "SurfaceControl";
        }

        List<AvcEncoder.CodecSummary> encoders = AvcEncoder.listAvcEncoders();
        AvcEncoder.LiveTestResult live;
        if (display != null && recommendedCapture != null) {
            live = AvcEncoder.runLiveProbe(display, encoders, allowSoftwareEncoder);
        } else {
            live = new AvcEncoder.LiveTestResult();
            live.ok = false;
            live.detail = "skipped because no display capture backend succeeded";
        }

        int cx = display != null ? display.logicalWidth / 2 : 200;
        int cy = display != null ? display.logicalHeight / 2 : 200;
        InputBridge.ProbeOutcome inputOutcome = InputBridge.probe(cx, cy);
        DeviceStateHelper.RotationStatus rot =
                DeviceStateHelper.probeRotation(display != null ? display.rotation : 0);
        DeviceStateHelper.PowerStatus power = DeviceStateHelper.probePower();

        JsonWriter jw = new JsonWriter().beginObject();
        jw.key("running_uid").value(uid);
        jw.key("sdk_int").value(sdkInt);
        jw.key("hidden_api_exempted").value(exempted);

        jw.key("display");
        if (display != null) {
            jw.beginObject()
                    .key("logical_width").value(display.logicalWidth)
                    .key("logical_height").value(display.logicalHeight)
                    .key("density_dpi").value(display.densityDpi)
                    .key("rotation").value(display.rotation)
                    .endObject()
                    .commaAfterComposite();
        } else {
            jw.nullValue();
        }

        jw.key("capture_display_manager")
                .beginObject()
                .key("available").value(dmOutcome.available)
                .key("detail").value(dmOutcome.detail)
                .endObject()
                .commaAfterComposite();

        jw.key("capture_surface_control")
                .beginObject()
                .key("available").value(scOutcome.available)
                .key("detail").value(scOutcome.detail)
                .endObject()
                .commaAfterComposite();

        jw.key("recommended_capture").value(recommendedCapture);

        jw.key("encoders").beginArray();
        for (AvcEncoder.CodecSummary c : encoders) {
            jw.beginObject()
                    .key("name").value(c.name)
                    .key("hardware").value(c.hardware)
                    .key("width_alignment").value(c.widthAlignment)
                    .key("height_alignment").value(c.heightAlignment)
                    .key("supports_surface_input").value(c.supportsSurfaceInput)
                    .endObject()
                    .commaAfterComposite();
        }
        jw.endArray().commaAfterComposite();

        jw.key("live_encode")
                .beginObject()
                .key("ok").value(live.ok)
                .key("encoder_name").value(live.encoderName)
                .key("fallback_tier").value(live.fallbackTier)
                .key("capture_backend").value(live.captureBackend)
                .key("encoded_width").value(live.encodedWidth)
                .key("encoded_height").value(live.encodedHeight)
                .key("frames_captured").value(live.framesCaptured)
                .key("idr_received").value(live.idrReceived)
                .key("sps_pps_prepended").value(live.spsPpsPrepended)
                .key("first_idr_bytes").value(live.firstIdrBytes)
                .key("first_idr_latency_ms").value(live.firstIdrLatencyMs)
                .key("detail").value(live.detail != null ? live.detail : "")
                .endObject()
                .commaAfterComposite();

        jw.key("input_manager")
                .beginObject()
                .key("available").value(inputOutcome.available)
                .key("mouse_hover_injected").value(inputOutcome.mouseHoverInjected)
                .key("detail").value(inputOutcome.detail)
                .endObject()
                .commaAfterComposite();

        jw.key("rotation")
                .beginObject()
                .key("available").value(rot.available)
                .key("current_rotation").value(rot.currentRotation)
                .key("accelerometer_rotation").value(rot.accelerometerRotation)
                .key("user_rotation").value(rot.userRotation)
                .key("detail").value(rot.detail)
                .endObject()
                .commaAfterComposite();

        jw.key("power")
                .beginObject()
                .key("screen_interactive").value(power.screenInteractive)
                .key("display_power_control_available").value(power.displayPowerControlAvailable)
                .key("detail").value(power.detail)
                .endObject()
                .commaAfterComposite();

        jw.endObject();
        System.out.println("RDPS_PROBE_JSON:" + jw);
    }
}
