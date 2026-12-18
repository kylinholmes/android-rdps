use thiserror::Error;

pub const IPC_MAGIC: u32 = 0x5244_5053; // "RDPS"
pub const IPC_VERSION: u16 = 1;
pub const HEADER_LEN: usize = 24;

pub const FLAG_KEYFRAME: u32 = 1 << 0;
pub const FLAG_CODEC_CONFIG: u32 = 1 << 1;
pub const FLAG_RAW_RGBA: u32 = 1 << 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
pub enum MsgType {
    ControlJson = 1,
    EventJson = 2,
    VideoAu = 3,
    InputCmd = 4,
    AudioPcm = 5,
}

impl TryFrom<u16> for MsgType {
    type Error = IpcError;

    fn try_from(value: u16) -> Result<Self, Self::Error> {
        match value {
            1 => Ok(Self::ControlJson),
            2 => Ok(Self::EventJson),
            3 => Ok(Self::VideoAu),
            4 => Ok(Self::InputCmd),
            5 => Ok(Self::AudioPcm),
            other => Err(IpcError::UnknownMsgType(other)),
        }
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum IpcError {
    #[error("invalid IPC magic: expected 0x{IPC_MAGIC:08x}, got 0x{0:08x}")]
    BadMagic(u32),
    #[error("unsupported IPC version: {0}")]
    UnsupportedVersion(u16),
    #[error("unknown IPC msg_type: {0}")]
    UnknownMsgType(u16),
    #[error("payload length {0} exceeds maximum 16 MiB")]
    PayloadTooLarge(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameHeader {
    pub msg_type: MsgType,
    pub pts_us: u64,
    pub flags: u32,
    pub payload_len: u32,
}

impl FrameHeader {
    pub const MAX_PAYLOAD_LEN: u32 = 16 * 1024 * 1024;

    pub fn encode(&self) -> [u8; HEADER_LEN] {
        let mut buf = [0u8; HEADER_LEN];
        buf[0..4].copy_from_slice(&IPC_MAGIC.to_le_bytes());
        buf[4..6].copy_from_slice(&IPC_VERSION.to_le_bytes());
        buf[6..8].copy_from_slice(&(self.msg_type as u16).to_le_bytes());
        buf[8..16].copy_from_slice(&self.pts_us.to_le_bytes());
        buf[16..20].copy_from_slice(&self.flags.to_le_bytes());
        buf[20..24].copy_from_slice(&self.payload_len.to_le_bytes());
        buf
    }

    pub fn decode(buf: &[u8; HEADER_LEN]) -> Result<Self, IpcError> {
        let magic = u32::from_le_bytes(buf[0..4].try_into().unwrap());
        if magic != IPC_MAGIC {
            return Err(IpcError::BadMagic(magic));
        }
        let version = u16::from_le_bytes(buf[4..6].try_into().unwrap());
        if version != IPC_VERSION {
            return Err(IpcError::UnsupportedVersion(version));
        }
        let msg_type = MsgType::try_from(u16::from_le_bytes(buf[6..8].try_into().unwrap()))?;
        let pts_us = u64::from_le_bytes(buf[8..16].try_into().unwrap());
        let flags = u32::from_le_bytes(buf[16..20].try_into().unwrap());
        let payload_len = u32::from_le_bytes(buf[20..24].try_into().unwrap());
        if payload_len > Self::MAX_PAYLOAD_LEN {
            return Err(IpcError::PayloadTooLarge(payload_len));
        }
        Ok(Self {
            msg_type,
            pts_us,
            flags,
            payload_len,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AnnexBInfo {
    pub has_sps: bool,
    pub has_pps: bool,
    pub has_idr: bool,
}

impl AnnexBInfo {
    pub fn is_complete_idr(&self) -> bool {
        self.has_sps && self.has_pps && self.has_idr
    }
}

/// Scans an H.264 Annex-B access unit (`00 00 01` or `00 00 00 01` start codes)
/// to verify presence of SPS (NAL 7), PPS (NAL 8), and IDR slice (NAL 5).
pub fn inspect_annex_b(au: &[u8]) -> AnnexBInfo {
    let mut info = AnnexBInfo::default();
    let mut i = 0usize;
    while i + 3 < au.len() {
        let nal_offset = if au[i] == 0 && au[i + 1] == 0 && au[i + 2] == 1 {
            Some(i + 3)
        } else if i + 4 < au.len()
            && au[i] == 0
            && au[i + 1] == 0
            && au[i + 2] == 0
            && au[i + 3] == 1
        {
            Some(i + 4)
        } else {
            None
        };

        if let Some(off) = nal_offset {
            if off < au.len() {
                let nal_type = au[off] & 0x1f;
                match nal_type {
                    5 => info.has_idr = true,
                    7 => info.has_sps = true,
                    8 => info.has_pps = true,
                    _ => {}
                }
            }
            i = off + 1;
        } else {
            i += 1;
        }
    }
    info
}

#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn verify_unix_peer_uid(fd: std::os::fd::RawFd, allowed_uids: &[u32]) -> Result<u32, String> {
    let mut cred = libc::ucred {
        pid: 0,
        uid: u32::MAX,
        gid: u32::MAX,
    };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: Standard `getsockopt(SO_PEERCRED)` with properly sized `libc::ucred`.
    let rc = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast::<libc::c_void>(),
            &mut len,
        )
    };
    if rc < 0 {
        return Err(format!(
            "getsockopt(SO_PEERCRED) failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    if !allowed_uids.contains(&cred.uid) {
        return Err(format!(
            "unauthorized peer uid={} (expected one of {:?})",
            cred.uid, allowed_uids
        ));
    }
    Ok(cred.uid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipc_header_roundtrip() {
        let hdr = FrameHeader {
            msg_type: MsgType::VideoAu,
            pts_us: 123_456_789,
            flags: FLAG_KEYFRAME,
            payload_len: 4096,
        };
        let bytes = hdr.encode();
        assert_eq!(FrameHeader::decode(&bytes).unwrap(), hdr);
    }

    #[test]
    fn detects_sps_pps_and_idr_in_annex_b_stream() {
        let sample = [
            0, 0, 0, 1, 0x67, 0x42, 0x00, 0x1e, // SPS (type 7)
            0, 0, 0, 1, 0x68, 0xce, 0x3c, 0x80, // PPS (type 8)
            0, 0, 1, 0x65, 0x88, 0x84, // IDR (type 5)
        ];
        let info = inspect_annex_b(&sample);
        assert!(info.is_complete_idr());

        let p_frame = [0, 0, 0, 1, 0x41, 0x9a]; // Non-IDR slice (type 1)
        let p_info = inspect_annex_b(&p_frame);
        assert!(!p_info.is_complete_idr());
        assert!(!p_info.has_idr);
    }
}
