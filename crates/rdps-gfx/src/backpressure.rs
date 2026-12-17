#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GopGateState {
    WaitingForIdr,
    Streaming,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameDecision {
    /// Frame is valid and within the ack window; transmit over RDPGFX.
    Send,
    /// Backpressure or broken GOP triggered; drop this frame and immediately issue `RequestKeyframe`.
    DropAndRequestKeyframe,
    /// Already waiting for a fresh IDR; drop P-frame silently without spamming keyframe requests.
    DropWaitingForIdr,
}

/// Enforces GOP integrity under client `FrameAcknowledge` backpressure.
/// Never transmits a P-frame after any frame in the current GOP has been dropped.
#[derive(Debug, Clone)]
pub struct GopBackpressureGate {
    state: GopGateState,
    in_flight: u32,
    max_in_flight: u32,
    keyframe_requested: bool,
    dropped_frames: u64,
}

impl GopBackpressureGate {
    pub fn new(max_in_flight: u32) -> Self {
        Self {
            state: GopGateState::WaitingForIdr,
            in_flight: 0,
            max_in_flight: max_in_flight.max(1),
            keyframe_requested: false,
            dropped_frames: 0,
        }
    }

    pub fn state(&self) -> GopGateState {
        self.state
    }

    pub fn in_flight(&self) -> u32 {
        self.in_flight
    }

    pub fn dropped_frames(&self) -> u64 {
        self.dropped_frames
    }

    pub fn on_frame(&mut self, is_idr: bool, has_sps_pps: bool) -> FrameDecision {
        let window_open = self.in_flight < self.max_in_flight;

        match self.state {
            GopGateState::WaitingForIdr => {
                if is_idr && has_sps_pps && window_open {
                    self.state = GopGateState::Streaming;
                    self.keyframe_requested = false;
                    self.in_flight += 1;
                    FrameDecision::Send
                } else {
                    self.dropped_frames += 1;
                    if !self.keyframe_requested {
                        self.keyframe_requested = true;
                        FrameDecision::DropAndRequestKeyframe
                    } else {
                        FrameDecision::DropWaitingForIdr
                    }
                }
            }
            GopGateState::Streaming => {
                if !window_open || (is_idr && !has_sps_pps) {
                    self.state = GopGateState::WaitingForIdr;
                    self.keyframe_requested = true;
                    self.dropped_frames += 1;
                    FrameDecision::DropAndRequestKeyframe
                } else {
                    self.in_flight += 1;
                    FrameDecision::Send
                }
            }
        }
    }

    pub fn on_frame_ack(&mut self, acked_count: u32) {
        self.in_flight = self.in_flight.saturating_sub(acked_count);
    }

    /// Synchronizes `in_flight` directly with `GraphicsPipelineServer::frames_in_flight()`
    /// (which natively accounts for `SUSPEND_FRAME_ACKNOWLEDGEMENT` and batch ACKs).
    pub fn sync_in_flight(&mut self, actual_in_flight: u32, max_in_flight: u32) {
        self.in_flight = actual_in_flight;
        if max_in_flight > 0 {
            self.max_in_flight = max_in_flight;
        }
    }

    /// Marks a dropped frame / sequence gap between encoder and transport so subsequent
    /// P-frames in the broken GOP are dropped until a fresh `SPS+PPS+IDR` arrives.
    pub fn on_sequence_gap(&mut self) {
        self.state = GopGateState::WaitingForIdr;
        self.dropped_frames += 1;
    }

    pub fn on_reset_or_rotate(&mut self) {
        self.state = GopGateState::WaitingForIdr;
        self.in_flight = 0;
        self.keyframe_requested = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_p_frames_until_first_idr_with_sps_pps() {
        let mut gate = GopBackpressureGate::new(3);
        assert_eq!(
            gate.on_frame(false, false),
            FrameDecision::DropAndRequestKeyframe
        );
        assert_eq!(
            gate.on_frame(false, false),
            FrameDecision::DropWaitingForIdr
        );
        // IDR without SPS/PPS is rejected too
        assert_eq!(gate.on_frame(true, false), FrameDecision::DropWaitingForIdr);
        // Valid IDR opens stream
        assert_eq!(gate.on_frame(true, true), FrameDecision::Send);
        assert_eq!(gate.state(), GopGateState::Streaming);
        assert_eq!(gate.on_frame(false, false), FrameDecision::Send);
    }

    #[test]
    fn drops_entire_remaining_gop_on_backpressure_until_new_idr() {
        let mut gate = GopBackpressureGate::new(2);
        assert_eq!(gate.on_frame(true, true), FrameDecision::Send);
        assert_eq!(gate.on_frame(false, false), FrameDecision::Send);
        // Window full (2 in flight): next P-frame trips backpressure
        assert_eq!(
            gate.on_frame(false, false),
            FrameDecision::DropAndRequestKeyframe
        );
        assert_eq!(gate.state(), GopGateState::WaitingForIdr);

        // Even after client ACKs all frames, subsequent P-frames MUST still be dropped!
        gate.on_frame_ack(2);
        assert_eq!(gate.in_flight(), 0);
        assert_eq!(
            gate.on_frame(false, false),
            FrameDecision::DropWaitingForIdr
        );

        // Fresh IDR with SPS/PPS cleanly resumes streaming
        assert_eq!(gate.on_frame(true, true), FrameDecision::Send);
        assert_eq!(gate.state(), GopGateState::Streaming);
    }
}
