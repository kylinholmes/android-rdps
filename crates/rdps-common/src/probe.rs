use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemProbeReport {
    pub rdpsd_version: String,
    pub os_arch: String,
    pub root_env: RootEnvProbe,
    pub uinput: UinputProbe,
    pub helper_spawn_mode: Option<String>,
    pub helper_error: Option<String>,
    pub helper: Option<HelperProbeReport>,
    pub ready_for_rdp: bool,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RootEnvProbe {
    pub uid: u32,
    pub gid: u32,
    pub root_manager: String,
    pub selinux_mode: String,
    pub selinux_context: String,
    pub android_release: Option<String>,
    pub sdk_int: Option<u32>,
    pub device_model: Option<String>,
    pub rom_display_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UinputProbe {
    pub device_exists: bool,
    pub can_create_virtual_device: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelperProbeReport {
    pub running_uid: i32,
    pub sdk_int: i32,
    pub hidden_api_exempted: bool,
    pub display: Option<DisplayInfoProbe>,
    pub capture_display_manager: CaptureBackendProbe,
    pub capture_surface_control: CaptureBackendProbe,
    pub recommended_capture: Option<String>,
    pub encoders: Vec<EncoderInfo>,
    pub live_encode: LiveEncodeProbe,
    pub input_manager: InputProbe,
    pub rotation: RotationProbe,
    pub power: PowerProbe,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DisplayInfoProbe {
    pub logical_width: i32,
    pub logical_height: i32,
    pub density_dpi: i32,
    pub rotation: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CaptureBackendProbe {
    pub available: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncoderInfo {
    pub name: String,
    pub hardware: bool,
    pub width_alignment: i32,
    pub height_alignment: i32,
    pub supports_surface_input: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveEncodeProbe {
    pub ok: bool,
    pub encoder_name: Option<String>,
    pub fallback_tier: Option<String>,
    pub capture_backend: Option<String>,
    pub encoded_width: i32,
    pub encoded_height: i32,
    pub frames_captured: i32,
    pub idr_received: bool,
    pub sps_pps_prepended: bool,
    pub first_idr_bytes: i32,
    pub first_idr_latency_ms: i64,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InputProbe {
    pub available: bool,
    pub mouse_hover_injected: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RotationProbe {
    pub available: bool,
    pub current_rotation: i32,
    pub accelerometer_rotation: i32,
    pub user_rotation: i32,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PowerProbe {
    pub screen_interactive: bool,
    pub display_power_control_available: bool,
    pub detail: String,
}

impl SystemProbeReport {
    pub fn format_human(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "=== android-rdps ROM Compatibility Probe (v{}) ===\n",
            self.rdpsd_version
        ));
        out.push_str(&format!("Arch           : {}\n", self.os_arch));
        out.push_str(&format!(
            "Process Identity: uid={}, gid={}, root_manager={}, selinux={} ({})\n",
            self.root_env.uid,
            self.root_env.gid,
            self.root_env.root_manager,
            self.root_env.selinux_mode,
            self.root_env.selinux_context
        ));
        if let Some(model) = &self.root_env.device_model {
            out.push_str(&format!(
                "Device / ROM   : {} | Android {} (API {}) | {}\n",
                model,
                self.root_env.android_release.as_deref().unwrap_or("?"),
                self.root_env.sdk_int.unwrap_or(0),
                self.root_env.rom_display_id.as_deref().unwrap_or("?")
            ));
        }
        out.push_str(&format!(
            "/dev/uinput    : exists={}, create_dev={} ({})\n",
            self.uinput.device_exists, self.uinput.can_create_virtual_device, self.uinput.detail
        ));

        if let Some(mode) = &self.helper_spawn_mode {
            out.push_str(&format!("Helper Spawn   : OK (mode={mode})\n"));
        } else if let Some(err) = &self.helper_error {
            out.push_str(&format!("Helper Spawn   : FAILED ({err})\n"));
        }

        if let Some(h) = &self.helper {
            out.push_str(&format!(
                "Helper Runtime : uid={}, sdk_int={}, hidden_api_exempted={}\n",
                h.running_uid, h.sdk_int, h.hidden_api_exempted
            ));
            if let Some(d) = &h.display {
                out.push_str(&format!(
                    "Display 0      : {}x{} @ {}dpi (rotation={})\n",
                    d.logical_width, d.logical_height, d.density_dpi, d.rotation
                ));
            }
            out.push_str(&format!(
                "Capture Path A : DisplayManager  -> {} ({})\n",
                if h.capture_display_manager.available {
                    "PASS"
                } else {
                    "FAIL"
                },
                h.capture_display_manager.detail
            ));
            out.push_str(&format!(
                "Capture Path B : SurfaceControl  -> {} ({})\n",
                if h.capture_surface_control.available {
                    "PASS"
                } else {
                    "FAIL"
                },
                h.capture_surface_control.detail
            ));
            out.push_str(&format!(
                "Capture Choice : {}\n",
                h.recommended_capture.as_deref().unwrap_or("NONE")
            ));

            out.push_str(&format!("AVC Encoders   : {} found\n", h.encoders.len()));
            for enc in &h.encoders {
                out.push_str(&format!(
                    "  - {} [hw={}, surface={}, align={}x{}]\n",
                    enc.name,
                    enc.hardware,
                    enc.supports_surface_input,
                    enc.width_alignment,
                    enc.height_alignment
                ));
            }

            out.push_str(&format!(
                "Live H.264 Test: {} | encoder={} (tier={}) via {} | {}x{} | frames={} | idr={} (sps_pps={}, {}B in {}ms) | {}\n",
                if h.live_encode.ok { "PASS" } else { "FAIL" },
                h.live_encode.encoder_name.as_deref().unwrap_or("-"),
                h.live_encode.fallback_tier.as_deref().unwrap_or("-"),
                h.live_encode.capture_backend.as_deref().unwrap_or("-"),
                h.live_encode.encoded_width,
                h.live_encode.encoded_height,
                h.live_encode.frames_captured,
                h.live_encode.idr_received,
                h.live_encode.sps_pps_prepended,
                h.live_encode.first_idr_bytes,
                h.live_encode.first_idr_latency_ms,
                h.live_encode.detail
            ));
            out.push_str(&format!(
                "InputManager   : {} (mouse_hover={}) | {}\n",
                if h.input_manager.available {
                    "PASS"
                } else {
                    "FAIL"
                },
                h.input_manager.mouse_hover_injected,
                h.input_manager.detail
            ));
            out.push_str(&format!(
                "Rotation API   : {} (rot={}, accel_rot={}, user_rot={}) | {}\n",
                if h.rotation.available { "PASS" } else { "FAIL" },
                h.rotation.current_rotation,
                h.rotation.accelerometer_rotation,
                h.rotation.user_rotation,
                h.rotation.detail
            ));
            out.push_str(&format!(
                "Power / Screen : interactive={}, turn_screen_off_api={} | {}\n",
                h.power.screen_interactive, h.power.display_power_control_available, h.power.detail
            ));
        }

        out.push_str(&format!(
            "\nOVERALL VERDICT: {}\n",
            if self.ready_for_rdp {
                "READY"
            } else {
                "NOT READY"
            }
        ));
        for note in &self.notes {
            out.push_str(&format!("  * {note}\n"));
        }
        out
    }
}
