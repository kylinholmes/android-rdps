//! Real-time RDP Audio Output (`RDPSND` / `AUDIO_PLAYBACK_DVC`, MS-RDPEA) bridge streaming
//! lossless 48 kHz / 44.1 kHz 16-bit stereo PCM from Android `REMOTE_SUBMIX` to Windows `mstsc.exe`.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use ironrdp_rdpsnd::pdu::{AudioFormat, WaveFormat};
use ironrdp_rdpsnd::server::{
    NegotiatedFormat, RdpsndError, RdpsndServerHandler, RdpsndServerMessage, RdpsndTransport,
};
use ironrdp_server::{ServerEvent, ServerEventSender, SoundServerFactory};
use tokio::sync::{mpsc, watch};

/// Drop incoming PCM chunks if the client already has >= 18 unconfirmed waves (~360ms in-flight)
/// so audio stays tightly synchronized with the H.264 video stream without drifting.
const MAX_UNCONFIRMED_WAVES: usize = 18;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioFormatSpec {
    pub sample_rate: u32,
    pub channels: u16,
}

struct AudioHubInner {
    server_event_tx: Option<mpsc::UnboundedSender<ServerEvent>>,
    active_session_id: u64,
    next_handler_id: u64,
    active_handler_id: u64,
    negotiated_tx: watch::Sender<Option<AudioFormatSpec>>,
    unconfirmed_waves: Arc<AtomicUsize>,
}

/// Shared coordinator between `AndroidSoundFactory` / `AndroidRdpsndHandler` and the active
/// `AndroidDisplayUpdates` session bridge.
#[derive(Clone)]
pub struct AudioHub {
    inner: Arc<Mutex<AudioHubInner>>,
}

impl std::fmt::Debug for AudioHub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AudioHub").finish_non_exhaustive()
    }
}

impl Default for AudioHub {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioHub {
    pub fn new() -> Self {
        let (negotiated_tx, _) = watch::channel(None);
        Self {
            inner: Arc::new(Mutex::new(AudioHubInner {
                server_event_tx: None,
                active_session_id: 0,
                next_handler_id: 0,
                active_handler_id: 0,
                negotiated_tx,
                unconfirmed_waves: Arc::new(AtomicUsize::new(0)),
            })),
        }
    }

    pub fn set_server_event_sender(&self, tx: mpsc::UnboundedSender<ServerEvent>) {
        self.inner.lock().unwrap().server_event_tx = Some(tx);
    }

    /// Registers a new active RDP session and returns `(session_id, negotiated_format_rx)`.
    pub fn attach_session(&self) -> (u64, watch::Receiver<Option<AudioFormatSpec>>) {
        let mut guard = self.inner.lock().unwrap();
        guard.active_session_id = guard.active_session_id.wrapping_add(1);
        let id = guard.active_session_id;
        let rx = guard.negotiated_tx.subscribe();
        (id, rx)
    }

    /// Detaches the RDP session matching `session_id`.
    pub fn detach_session(&self, session_id: u64) {
        let guard = self.inner.lock().unwrap();
        if guard.active_session_id == session_id {
            let _ = guard.negotiated_tx.send(None);
            guard.unconfirmed_waves.store(0, Ordering::Relaxed);
        }
    }

    pub fn current_negotiated(&self) -> Option<AudioFormatSpec> {
        *self.inner.lock().unwrap().negotiated_tx.borrow()
    }

    /// Forwards a 20ms signed 16-bit PCM chunk to the RDP client over `AUDIO_PLAYBACK_DVC`/`RDPSND`.
    pub fn send_pcm_wave(&self, pts_us: u64, pcm: Vec<u8>) {
        if pcm.is_empty() {
            return;
        }
        let (tx_opt, unconfirmed) = {
            let guard = self.inner.lock().unwrap();
            if guard.negotiated_tx.borrow().is_none() {
                return;
            }
            (
                guard.server_event_tx.clone(),
                guard.unconfirmed_waves.load(Ordering::Relaxed),
            )
        };
        if unconfirmed >= MAX_UNCONFIRMED_WAVES {
            tracing::debug!(
                unconfirmed,
                "RDPSND audio backpressured; dropping stale 20ms PCM chunk to keep A/V sync"
            );
            return;
        }
        if let Some(tx) = tx_opt {
            let ts_ms = ((pts_us / 1000) & 0xFFFF_FFFF) as u32;
            let _ = tx.send(ServerEvent::Rdpsnd(RdpsndServerMessage::Wave(pcm, ts_ms)));
        }
    }

    fn allocate_handler_id(&self) -> u64 {
        let mut guard = self.inner.lock().unwrap();
        guard.next_handler_id = guard.next_handler_id.wrapping_add(1);
        guard.active_handler_id = guard.next_handler_id;
        guard.unconfirmed_waves.store(0, Ordering::Relaxed);
        let _ = guard.negotiated_tx.send(None);
        guard.next_handler_id
    }

    fn on_stream_started(&self, handler_id: u64, spec: AudioFormatSpec) {
        let mut guard = self.inner.lock().unwrap();
        guard.active_handler_id = handler_id;
        guard.unconfirmed_waves.store(0, Ordering::Relaxed);
        let _ = guard.negotiated_tx.send(Some(spec));
    }

    fn on_stream_stopped(&self, handler_id: u64) {
        let guard = self.inner.lock().unwrap();
        if guard.active_handler_id == handler_id {
            guard.unconfirmed_waves.store(0, Ordering::Relaxed);
            let _ = guard.negotiated_tx.send(None);
        }
    }

    fn unconfirmed_counter(&self) -> Arc<AtomicUsize> {
        self.inner.lock().unwrap().unconfirmed_waves.clone()
    }
}

pub struct AndroidSoundFactory {
    hub: AudioHub,
}

impl AndroidSoundFactory {
    pub fn new(hub: AudioHub) -> Self {
        Self { hub }
    }
}

impl ServerEventSender for AndroidSoundFactory {
    fn set_sender(&mut self, sender: mpsc::UnboundedSender<ServerEvent>) {
        self.hub.set_server_event_sender(sender);
    }
}

impl SoundServerFactory for AndroidSoundFactory {
    fn build_backend(&self) -> Box<dyn RdpsndServerHandler> {
        let handler_id = self.hub.allocate_handler_id();
        Box::new(AndroidRdpsndHandler {
            handler_id,
            formats: supported_pcm_formats(),
            hub: self.hub.clone(),
            unconfirmed: self.hub.unconfirmed_counter(),
        })
    }

    fn transport(&self) -> RdpsndTransport {
        // Offer `AUDIO_PLAYBACK_DVC` over DRDYNVC (preferred by Windows 10/11 mstsc.exe),
        // with automatic fallback to the `RDPSND` static virtual channel.
        RdpsndTransport::Dynamic
    }
}

#[derive(Debug)]
struct AndroidRdpsndHandler {
    handler_id: u64,
    formats: Vec<AudioFormat>,
    hub: AudioHub,
    unconfirmed: Arc<AtomicUsize>,
}

impl RdpsndServerHandler for AndroidRdpsndHandler {
    fn get_formats(&self) -> &[AudioFormat] {
        &self.formats
    }

    fn choose_format<'a>(
        &mut self,
        common: &'a [NegotiatedFormat],
    ) -> Option<&'a NegotiatedFormat> {
        // `common` is already ordered in our server preference order (48 kHz stereo PCM first,
        // 44.1 kHz stereo PCM second).
        common.first()
    }

    fn start(&mut self, format: &NegotiatedFormat) -> Result<(), Box<dyn RdpsndError>> {
        let fmt = format.format();
        let spec = AudioFormatSpec {
            sample_rate: fmt.n_samples_per_sec,
            channels: fmt.n_channels,
        };
        tracing::info!(
            sample_rate = spec.sample_rate,
            channels = spec.channels,
            bits = fmt.bits_per_sample,
            "RDPSND audio playback channel negotiated and ready"
        );
        self.hub.on_stream_started(self.handler_id, spec);
        Ok(())
    }

    fn stop(&mut self) {
        tracing::info!("RDPSND audio playback channel stopped");
        self.hub.on_stream_stopped(self.handler_id);
    }

    fn unconfirmed_waves_changed(&mut self, unconfirmed: usize) {
        self.unconfirmed.store(unconfirmed, Ordering::Relaxed);
    }
}

pub fn supported_pcm_formats() -> Vec<AudioFormat> {
    vec![
        AudioFormat {
            format: WaveFormat::PCM,
            n_channels: 2,
            n_samples_per_sec: 48_000,
            n_avg_bytes_per_sec: 48_000 * 4,
            n_block_align: 4,
            bits_per_sample: 16,
            data: None,
        },
        AudioFormat {
            format: WaveFormat::PCM,
            n_channels: 2,
            n_samples_per_sec: 44_100,
            n_avg_bytes_per_sec: 44_100 * 4,
            n_block_align: 4,
            bits_per_sample: 16,
            data: None,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offers_standard_48k_and_44k1_stereo_pcm_formats() {
        let fmts = supported_pcm_formats();
        assert_eq!(fmts.len(), 2);
        assert_eq!(fmts[0].format, WaveFormat::PCM);
        assert_eq!(fmts[0].n_samples_per_sec, 48_000);
        assert_eq!(fmts[0].n_channels, 2);
        assert_eq!(fmts[0].bits_per_sample, 16);
        assert_eq!(fmts[0].n_block_align, 4);
        assert_eq!(fmts[1].n_samples_per_sec, 44_100);
    }

    #[test]
    fn backpressure_drops_waves_when_unconfirmed_exceeds_limit() {
        let hub = AudioHub::new();
        let (tx, mut rx) = mpsc::unbounded_channel();
        hub.set_server_event_sender(tx);
        let (_sid, _neg_rx) = hub.attach_session();
        let hid = hub.allocate_handler_id();
        hub.on_stream_started(
            hid,
            AudioFormatSpec {
                sample_rate: 48_000,
                channels: 2,
            },
        );

        // Under limit -> delivered
        hub.send_pcm_wave(20_000, vec![1u8; 3840]);
        assert!(matches!(
            rx.try_recv(),
            Ok(ServerEvent::Rdpsnd(RdpsndServerMessage::Wave(_, 20)))
        ));

        // Over backpressure threshold -> dropped to preserve A/V sync
        hub.unconfirmed_counter()
            .store(MAX_UNCONFIRMED_WAVES, Ordering::Relaxed);
        hub.send_pcm_wave(40_000, vec![2u8; 3840]);
        assert!(rx.try_recv().is_err());
    }
}
