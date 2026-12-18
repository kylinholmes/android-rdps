//! Bidirectional RDP Clipboard (`CLIPRDR`, MS-RDPECLIP) bridge between Windows `mstsc.exe` and
//! Android's `IClipboard` service via `rdps-helper`.
//!
//! Supports `CF_UNICODETEXT` (UTF-16LE with CRLF, full Chinese/Emoji/Unicode) and `CF_TEXT`
//! fallback, with echo-loop suppression and a 1 MiB text safety cap.

use std::sync::{Arc, Mutex};

use ironrdp_cliprdr::backend::{ClipboardMessage, CliprdrBackend, CliprdrBackendFactory};
use ironrdp_cliprdr::pdu::{
    ClipboardFormat, ClipboardFormatId, ClipboardGeneralCapabilityFlags, FileContentsRequest,
    FileContentsResponse, FormatDataRequest, FormatDataResponse, LockDataId,
};
use ironrdp_core::{IntoOwned as _, impl_as_any};
use ironrdp_server::{CliprdrServerFactory, ServerEvent, ServerEventSender};
use tokio::sync::mpsc;

const MAX_CLIPBOARD_BYTES: usize = 1024 * 1024; // 1 MiB safety cap

#[derive(Default)]
struct ClipboardHubInner {
    server_event_tx: Option<mpsc::UnboundedSender<ServerEvent>>,
    active_session_id: u64,
    remote_to_android_tx: Option<mpsc::UnboundedSender<String>>,
    pending_remote_to_android: Option<String>,
    channel_ready: bool,
    /// Latest Android text normalized to Windows CRLF for answering `FormatDataRequest`.
    android_text_crlf: Option<String>,
    /// Latest text synced in either direction (normalized to LF) to suppress echo loops.
    last_synced_lf: Option<String>,
}

/// Shared bidirectional clipboard coordinator linking `AndroidCliprdrBackend` (RDP `CLIPRDR` SVC)
/// with the active `SessionBridge` (`rdps-helper` `IClipboard`).
#[derive(Clone, Default)]
pub struct ClipboardHub {
    inner: Arc<Mutex<ClipboardHubInner>>,
}

impl std::fmt::Debug for ClipboardHub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClipboardHub").finish_non_exhaustive()
    }
}

impl ClipboardHub {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_server_event_sender(&self, tx: mpsc::UnboundedSender<ServerEvent>) {
        self.inner.lock().unwrap().server_event_tx = Some(tx);
    }

    /// Attaches the active RDP session's Windows -> Android clipboard sink, returning a
    /// generation token for race-free detachment under `ConnectionPolicy::Preempt`.
    pub fn attach_session(&self, remote_to_android_tx: mpsc::UnboundedSender<String>) -> u64 {
        let mut guard = self.inner.lock().unwrap();
        guard.active_session_id = guard.active_session_id.wrapping_add(1);
        let id = guard.active_session_id;
        if let Some(pending) = guard.pending_remote_to_android.take() {
            let _ = remote_to_android_tx.send(pending);
        }
        guard.remote_to_android_tx = Some(remote_to_android_tx);
        guard.android_text_crlf = None;
        id
    }

    /// Detaches the RDP session matching `session_id` when disconnected.
    pub fn detach_session(&self, session_id: u64) {
        let mut guard = self.inner.lock().unwrap();
        if guard.active_session_id == session_id {
            guard.remote_to_android_tx = None;
            guard.pending_remote_to_android = None;
            guard.channel_ready = false;
            guard.last_synced_lf = None;
        }
    }

    /// Called when `rdps-helper` observes a new plain-text copy on Android.
    pub fn on_android_clipboard_changed(&self, raw_text: String) {
        let lf = clamp_utf8_bytes(&normalize_to_lf(&raw_text), MAX_CLIPBOARD_BYTES);
        if lf.is_empty() {
            return;
        }
        let tx_opt = {
            let mut guard = self.inner.lock().unwrap();
            if guard.last_synced_lf.as_deref() == Some(lf.as_str()) {
                return;
            }
            guard.last_synced_lf = Some(lf.clone());
            guard.android_text_crlf = Some(normalize_to_crlf(&lf));
            if guard.channel_ready {
                guard.server_event_tx.clone()
            } else {
                None
            }
        };

        if let Some(tx) = tx_opt {
            tracing::debug!(
                bytes = lf.len(),
                "Advertising Android clipboard text to RDP client"
            );
            let _ = tx.send(ServerEvent::Clipboard(ClipboardMessage::SendInitiateCopy(
                supported_text_formats(),
            )));
        }
    }

    fn on_channel_ready(&self) {
        let advertise = {
            let mut guard = self.inner.lock().unwrap();
            guard.channel_ready = true;
            if guard.android_text_crlf.is_some() {
                guard.server_event_tx.clone()
            } else {
                None
            }
        };
        if let Some(tx) = advertise {
            let _ = tx.send(ServerEvent::Clipboard(ClipboardMessage::SendInitiateCopy(
                supported_text_formats(),
            )));
        }
    }

    fn send_server_clipboard_msg(&self, msg: ClipboardMessage) {
        let tx_opt = self.inner.lock().unwrap().server_event_tx.clone();
        if let Some(tx) = tx_opt {
            let _ = tx.send(ServerEvent::Clipboard(msg));
        }
    }

    fn deliver_remote_text_to_android(&self, raw_text: &str) {
        let lf = clamp_utf8_bytes(&normalize_to_lf(raw_text), MAX_CLIPBOARD_BYTES);
        if lf.is_empty() {
            return;
        }
        let tx_opt = {
            let mut guard = self.inner.lock().unwrap();
            guard.last_synced_lf = Some(lf.clone());
            if guard.remote_to_android_tx.is_none() {
                guard.pending_remote_to_android = Some(lf.clone());
                None
            } else {
                guard.remote_to_android_tx.clone()
            }
        };
        if let Some(tx) = tx_opt {
            tracing::debug!(
                bytes = lf.len(),
                "Forwarding RDP client clipboard text to Android"
            );
            let _ = tx.send(lf);
        }
    }

    fn latest_android_text_crlf(&self) -> Option<String> {
        self.inner.lock().unwrap().android_text_crlf.clone()
    }
}

pub struct AndroidCliprdrFactory {
    hub: ClipboardHub,
}

impl AndroidCliprdrFactory {
    pub fn new(hub: ClipboardHub) -> Self {
        Self { hub }
    }
}

impl ServerEventSender for AndroidCliprdrFactory {
    fn set_sender(&mut self, sender: mpsc::UnboundedSender<ServerEvent>) {
        self.hub.set_server_event_sender(sender);
    }
}

impl CliprdrBackendFactory for AndroidCliprdrFactory {
    fn build_cliprdr_backend(&self) -> Box<dyn CliprdrBackend> {
        Box::new(AndroidCliprdrBackend {
            hub: self.hub.clone(),
            pending_format: None,
        })
    }
}

impl CliprdrServerFactory for AndroidCliprdrFactory {}

#[derive(Debug)]
struct AndroidCliprdrBackend {
    hub: ClipboardHub,
    pending_format: Option<ClipboardFormatId>,
}

impl_as_any!(AndroidCliprdrBackend);

impl CliprdrBackend for AndroidCliprdrBackend {
    fn temporary_directory(&self) -> &str {
        "/data/local/tmp"
    }

    fn client_capabilities(&self) -> ClipboardGeneralCapabilityFlags {
        ClipboardGeneralCapabilityFlags::USE_LONG_FORMAT_NAMES
    }

    fn on_ready(&mut self) {
        tracing::info!("CLIPRDR clipboard channel ready (bidirectional UTF-16LE text sync active)");
        self.hub.on_channel_ready();
    }

    fn on_request_format_list(&mut self) {
        if self.hub.latest_android_text_crlf().is_some() {
            self.hub
                .send_server_clipboard_msg(ClipboardMessage::SendInitiateCopy(
                    supported_text_formats(),
                ));
        }
    }

    fn on_process_negotiated_capabilities(
        &mut self,
        capabilities: ClipboardGeneralCapabilityFlags,
    ) {
        tracing::debug!(?capabilities, "CLIPRDR negotiated capabilities");
    }

    fn on_remote_copy(&mut self, available_formats: &[ClipboardFormat]) {
        // Prefer CF_UNICODETEXT (UTF-16LE, full Unicode/Chinese/Emoji), fallback to CF_TEXT.
        let chosen = if available_formats
            .iter()
            .any(|f| f.id == ClipboardFormatId::CF_UNICODETEXT)
        {
            Some(ClipboardFormatId::CF_UNICODETEXT)
        } else if available_formats
            .iter()
            .any(|f| f.id == ClipboardFormatId::CF_TEXT)
        {
            Some(ClipboardFormatId::CF_TEXT)
        } else {
            None
        };

        if let Some(fmt) = chosen {
            self.pending_format = Some(fmt);
            self.hub
                .send_server_clipboard_msg(ClipboardMessage::SendInitiatePaste(fmt));
        }
    }

    fn on_format_data_request(&mut self, request: FormatDataRequest) {
        let resp = match self.hub.latest_android_text_crlf() {
            Some(text) if request.format == ClipboardFormatId::CF_UNICODETEXT => {
                FormatDataResponse::new_unicode_string(&text).into_owned()
            }
            Some(text) if request.format == ClipboardFormatId::CF_TEXT => {
                FormatDataResponse::new_string(&text).into_owned()
            }
            _ => FormatDataResponse::new_error().into_owned(),
        };
        self.hub
            .send_server_clipboard_msg(ClipboardMessage::SendFormatData(resp));
    }

    fn on_format_data_response(&mut self, response: FormatDataResponse<'_>) {
        let requested = self.pending_format.take();
        if response.is_error() {
            return;
        }
        let decoded = match requested {
            Some(ClipboardFormatId::CF_UNICODETEXT) => decode_utf16le_clipboard(response.data()),
            Some(ClipboardFormatId::CF_TEXT) => decode_ansi_clipboard(response.data()),
            _ => decode_utf16le_clipboard(response.data()),
        };
        if let Some(text) = decoded {
            self.hub.deliver_remote_text_to_android(&text);
        }
    }

    fn on_file_contents_request(&mut self, _request: FileContentsRequest) {}

    fn on_file_contents_response(&mut self, _response: FileContentsResponse<'_>) {}

    fn on_lock(&mut self, _data_id: LockDataId) {}

    fn on_unlock(&mut self, _data_id: LockDataId) {}
}

fn supported_text_formats() -> Vec<ClipboardFormat> {
    vec![
        ClipboardFormat::new(ClipboardFormatId::CF_UNICODETEXT),
        ClipboardFormat::new(ClipboardFormatId::CF_TEXT),
    ]
}

fn decode_utf16le_clipboard(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return None;
    }
    let mut units = Vec::with_capacity(bytes.len() / 2);
    for &[lo, hi] in bytes.as_chunks::<2>().0 {
        let u = u16::from_le_bytes([lo, hi]);
        if u == 0 {
            break;
        }
        units.push(u);
    }
    if units.is_empty() {
        return None;
    }
    Some(String::from_utf16_lossy(&units))
}

fn decode_ansi_clipboard(bytes: &[u8]) -> Option<String> {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    if end == 0 {
        return None;
    }
    Some(String::from_utf8_lossy(&bytes[..end]).into_owned())
}

fn normalize_to_lf(s: &str) -> String {
    if !s.contains('\r') {
        return s.to_string();
    }
    s.replace("\r\n", "\n").replace('\r', "\n")
}

fn normalize_to_crlf(s: &str) -> String {
    let lf = normalize_to_lf(s);
    lf.replace('\n', "\r\n")
}

fn clamp_utf8_bytes(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut idx = max_bytes;
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    s[..idx].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unicode_and_crlf_roundtrip_with_chinese_and_emoji() {
        let original = "你好世界\nAndroid RDPS 🚀\nLine 3";
        let crlf = normalize_to_crlf(original);
        assert_eq!(crlf, "你好世界\r\nAndroid RDPS 🚀\r\nLine 3");

        let resp = FormatDataResponse::new_unicode_string(&crlf);
        let decoded = decode_utf16le_clipboard(resp.data()).unwrap();
        assert_eq!(normalize_to_lf(&decoded), original);
    }

    #[test]
    fn echo_suppression_prevents_android_clipboard_loop() {
        let hub = ClipboardHub::new();
        let (srv_tx, mut srv_rx) = mpsc::unbounded_channel();
        let (and_tx, mut and_rx) = mpsc::unbounded_channel();
        hub.set_server_event_sender(srv_tx);
        let _sid = hub.attach_session(and_tx);
        hub.on_channel_ready();

        // 1. Windows sends "hello\r\n中文" -> forwarded to Android as LF.
        hub.deliver_remote_text_to_android("hello\r\n中文");
        assert_eq!(and_rx.try_recv().unwrap(), "hello\n中文");

        // 2. Android poller echoes the exact same text back -> suppressed (no InitiateCopy sent).
        hub.on_android_clipboard_changed("hello\n中文".to_string());
        assert!(srv_rx.try_recv().is_err());

        // 3. User copies something NEW on Android -> advertised to Windows!
        hub.on_android_clipboard_changed("新内容\n第二行".to_string());
        assert!(matches!(
            srv_rx.try_recv(),
            Ok(ServerEvent::Clipboard(ClipboardMessage::SendInitiateCopy(
                _
            )))
        ));
        assert_eq!(
            hub.latest_android_text_crlf().as_deref(),
            Some("新内容\r\n第二行")
        );
    }
}
