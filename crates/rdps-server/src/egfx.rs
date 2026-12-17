use std::sync::{Arc, Mutex};

use ironrdp_dvc::encode_dvc_messages;
use ironrdp_egfx::pdu::{
    Avc420Region, CapabilitiesAdvertisePdu, CapabilitiesV8Flags, CapabilitiesV10Flags,
    CapabilitiesV81Flags, CapabilitiesV103Flags, CapabilitiesV104Flags, CapabilitiesV107Flags,
    CapabilitySet,
};
use ironrdp_egfx::server::{FrameSubmissionError, GraphicsPipelineHandler, GraphicsPipelineServer};
use ironrdp_server::{
    EgfxServerMessage, GfxContext, GfxServerFactory, GfxServerHandle, ServerEvent,
    ServerEventSender,
};
use ironrdp_svc::ChannelFlags;
use tokio::sync::{mpsc, watch};

/// Shared per-connection signaling between `GraphicsPipelineHandler` (driven by DVC input)
/// and `AndroidDisplayUpdates` (driving zero-copy H.264 frame submission).
#[derive(Clone)]
pub struct EgfxSignalHub {
    ev_sender: Arc<Mutex<Option<mpsc::UnboundedSender<ServerEvent>>>>,
    ready_tx: Arc<watch::Sender<u64>>,
    declined_tx: Arc<watch::Sender<bool>>,
}

impl Default for EgfxSignalHub {
    fn default() -> Self {
        Self::new()
    }
}

impl EgfxSignalHub {
    pub fn new() -> Self {
        let (ready_tx, _) = watch::channel(0u64);
        let (declined_tx, _) = watch::channel(false);
        Self {
            ev_sender: Arc::new(Mutex::new(None)),
            ready_tx: Arc::new(ready_tx),
            declined_tx: Arc::new(declined_tx),
        }
    }

    pub fn subscribe_ready(&self) -> watch::Receiver<u64> {
        self.ready_tx.subscribe()
    }

    pub fn subscribe_declined(&self) -> watch::Receiver<bool> {
        self.declined_tx.subscribe()
    }

    pub fn set_event_sender(&self, sender: mpsc::UnboundedSender<ServerEvent>) {
        *self.ev_sender.lock().unwrap() = Some(sender);
    }

    /// Drains any pending ZGFX-wrapped EGFX PDUs from `gfx`, fragments them for `DRDYNVC`,
    /// and submits them to `RdpServer`'s outbound transport queue.
    pub fn flush_gfx_output(&self, gfx: &mut GraphicsPipelineServer) -> bool {
        if !gfx.has_pending_output() {
            return true;
        }
        let Some(channel_id) = gfx.channel_id() else {
            return false;
        };
        let dvc_msgs = gfx.drain_output();
        if dvc_msgs.is_empty() {
            return true;
        }
        let Ok(messages) = encode_dvc_messages(channel_id, dvc_msgs, ChannelFlags::SHOW_PROTOCOL)
        else {
            tracing::warn!("failed to encode EGFX DVC message batch");
            return false;
        };
        if let Some(sender) = self.ev_sender.lock().unwrap().as_ref() {
            sender
                .send(ServerEvent::Egfx(EgfxServerMessage::SendMessages {
                    messages,
                }))
                .is_ok()
        } else {
            false
        }
    }
}

pub struct AndroidGfxFactory {
    hub: EgfxSignalHub,
    max_frames_in_flight: u32,
}

impl AndroidGfxFactory {
    pub fn new(hub: EgfxSignalHub, max_frames_in_flight: u32) -> Self {
        Self {
            hub,
            max_frames_in_flight: max_frames_in_flight.max(1),
        }
    }
}

impl ServerEventSender for AndroidGfxFactory {
    fn set_sender(&mut self, sender: mpsc::UnboundedSender<ServerEvent>) {
        self.hub.set_event_sender(sender);
    }
}

impl GfxServerFactory for AndroidGfxFactory {
    fn build_gfx_handler(&self, _ctx: GfxContext) -> Box<dyn GraphicsPipelineHandler> {
        let _ = self.hub.declined_tx.send(false);
        Box::new(AndroidGfxHandler {
            ready_tx: self.hub.ready_tx.clone(),
            declined_tx: self.hub.declined_tx.clone(),
            max_frames_in_flight: self.max_frames_in_flight,
        })
    }
}

struct AndroidGfxHandler {
    ready_tx: Arc<watch::Sender<u64>>,
    declined_tx: Arc<watch::Sender<bool>>,
    max_frames_in_flight: u32,
}

impl GraphicsPipelineHandler for AndroidGfxHandler {
    fn capabilities_advertise(&mut self, pdu: &CapabilitiesAdvertisePdu) {
        tracing::debug!(
            cap_count = pdu.0.len(),
            "received client RDPGFX CapabilitiesAdvertise"
        );
    }

    fn accept_capabilities(&mut self, negotiated: &CapabilitySet) -> bool {
        let supports_avc = capability_set_supports_avc420(negotiated);
        if !supports_avc {
            tracing::warn!(
                ?negotiated,
                "client RDPGFX capabilities do not support H.264 AVC420; declining EGFX pipeline to fall back cleanly"
            );
            let _ = self.declined_tx.send(true);
            return false;
        }
        true
    }

    fn on_ready(&mut self, negotiated: &CapabilitySet) {
        let next_gen = self.ready_tx.borrow().wrapping_add(1);
        tracing::info!(
            generation = next_gen,
            ?negotiated,
            "RDPGFX AVC420 hardware graphics pipeline negotiated and ready"
        );
        let _ = self.ready_tx.send(next_gen);
    }

    fn max_frames_in_flight(&self) -> u32 {
        self.max_frames_in_flight
    }

    fn preferred_capabilities(&self) -> Vec<CapabilitySet> {
        vec![
            CapabilitySet::V10_7 {
                flags: CapabilitiesV107Flags::SMALL_CACHE,
            },
            CapabilitySet::V10_6Err {
                flags: CapabilitiesV104Flags::SMALL_CACHE,
            },
            CapabilitySet::V10_6 {
                flags: CapabilitiesV104Flags::SMALL_CACHE,
            },
            CapabilitySet::V10_5 {
                flags: CapabilitiesV104Flags::SMALL_CACHE,
            },
            CapabilitySet::V10_4 {
                flags: CapabilitiesV104Flags::SMALL_CACHE,
            },
            CapabilitySet::V10_3 {
                flags: CapabilitiesV103Flags::empty(),
            },
            CapabilitySet::V10_2 {
                flags: CapabilitiesV10Flags::SMALL_CACHE,
            },
            CapabilitySet::V10_1,
            CapabilitySet::V10 {
                flags: CapabilitiesV10Flags::SMALL_CACHE,
            },
            CapabilitySet::V8_1 {
                flags: CapabilitiesV81Flags::AVC420_ENABLED | CapabilitiesV81Flags::SMALL_CACHE,
            },
            CapabilitySet::V8 {
                flags: CapabilitiesV8Flags::SMALL_CACHE,
            },
        ]
    }
}

pub fn capability_set_supports_avc420(cap: &CapabilitySet) -> bool {
    match cap {
        CapabilitySet::V8 { .. } => false,
        CapabilitySet::V8_1 { flags } => flags.contains(CapabilitiesV81Flags::AVC420_ENABLED),
        CapabilitySet::V10 { flags } | CapabilitySet::V10_2 { flags } => {
            !flags.contains(CapabilitiesV10Flags::AVC_DISABLED)
        }
        CapabilitySet::V10_1 => true,
        CapabilitySet::V10_3 { flags } => !flags.contains(CapabilitiesV103Flags::AVC_DISABLED),
        CapabilitySet::V10_4 { flags }
        | CapabilitySet::V10_5 { flags }
        | CapabilitySet::V10_6 { flags }
        | CapabilitySet::V10_6Err { flags } => !flags.contains(CapabilitiesV104Flags::AVC_DISABLED),
        CapabilitySet::V10_7 { flags } => !flags.contains(CapabilitiesV107Flags::AVC_DISABLED),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EgfxSurfaceTopology {
    /// Full-desktop `(surface_w, surface_h)` output surface mapped directly at `(0, 0)` matching
    /// `DemandActivePdu` and `ResetGraphics` 1:1 so Windows 10/11 `mstsc.exe` aligns `IHWindowClass`
    /// (mouse input coordinates) and `OPWindowClass` (DXVA `AVC420` hardware video swapchain)
    /// identically at every window size and Smart-Sizing setting.
    pub video_surface_id: u16,
    pub video_w: u16,
    pub video_h: u16,
}

/// Resets the `(surface_w, surface_h)` EGFX monitor output buffer and maps a single 1:1
/// `(surface_w, surface_h)` DXVA `AVC420` surface at `(0, 0)`. Any pillarbox/letterbox margins
/// in `CanvasMode::Client` are composited zero-copy on Android's GPU by SurfaceFlinger's
/// `VirtualDisplay` projection so `DemandActive == ResetGraphics == CreateSurface` always holds.
pub fn configure_egfx_viewport_surface(
    gfx_handle: &GfxServerHandle,
    hub: &EgfxSignalHub,
    surface_w: u16,
    surface_h: u16,
) -> Option<EgfxSurfaceTopology> {
    let mut gfx = gfx_handle.lock().unwrap();
    if !gfx.is_ready() || !gfx.supports_avc420() {
        return None;
    }

    gfx.resize(surface_w, surface_h);

    let video_surface_id = gfx.create_surface(surface_w, surface_h)?;
    if !gfx.map_surface_to_output(video_surface_id, 0, 0) {
        return None;
    }

    let _ = hub.flush_gfx_output(&mut gfx);
    Some(EgfxSurfaceTopology {
        video_surface_id,
        video_w: surface_w,
        video_h: surface_h,
    })
}

/// Submits a single Annex-B H.264 access unit directly to the output-mapped `video_surface_id`
/// over `WireToSurface1(AVC420)` and flushes DVC output.
pub fn submit_egfx_avc420_au(
    gfx_handle: &GfxServerHandle,
    hub: &EgfxSignalHub,
    topo: EgfxSurfaceTopology,
    annex_b_au: &[u8],
    timestamp_ms: u32,
) -> Result<u32, FrameSubmissionError> {
    let region = Avc420Region::full_frame(topo.video_w, topo.video_h, 16);
    let mut gfx = gfx_handle.lock().unwrap();
    let frame_id = gfx.try_send_avc420_frame(
        topo.video_surface_id,
        annex_b_au,
        std::slice::from_ref(&region),
        timestamp_ms,
    )?;
    let _ = hub.flush_gfx_output(&mut gfx);
    Ok(frame_id)
}
