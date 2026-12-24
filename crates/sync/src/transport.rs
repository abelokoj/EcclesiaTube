//! Pluggable encrypted sync transports: local/mounted folder, WebDAV HTTP, and direct LAN peer TCP.

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use ecclesia_tube_core::SyncTransportKind;
use serde::{Deserialize, Serialize};

use crate::{SyncEnvelope, SyncError};

/// Metadata reference for an encrypted sync envelope stored on a remote transport.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteEnvelopeRef {
    /// Transport-specific unique envelope filename or identifier.
    pub id: String,
    /// Optional parsed source device label.
    pub device_id: Option<String>,
    /// Optional parsed Lamport clock.
    pub lamport_clock: Option<u64>,
}

/// Abstract transport storing and exchanging encrypted ECSP v1 [`SyncEnvelope`] blobs.
pub trait SyncTransport: Send + Sync {
    /// Returns the transport category.
    fn transport_kind(&self) -> SyncTransportKind;

    /// Uploads an encrypted envelope emitted by `device_id` and returns its remote identifier.
    ///
    /// # Errors
    /// Returns [`SyncError::Transport`] on I/O or protocol failure.
    fn push_envelope(&self, device_id: &str, envelope: &SyncEnvelope) -> Result<String, SyncError>;

    /// Lists all encrypted envelopes currently available on this transport.
    ///
    /// # Errors
    /// Returns [`SyncError::Transport`] on listing failure.
    fn list_envelopes(&self) -> Result<Vec<RemoteEnvelopeRef>, SyncError>;

    /// Downloads and decodes a single envelope by `remote_id`.
    ///
    /// # Errors
    /// Returns [`SyncError::Transport`] or [`SyncError::AuthenticationFailed`] on read/decode failure.
    fn fetch_envelope(&self, remote_id: &str) -> Result<SyncEnvelope, SyncError>;
}

// -------------------------------------------------------------------------
// 1. Local / Cloud-Mounted Folder Transport
// -------------------------------------------------------------------------

/// Stores atomic `.ecsp` envelope files in a local or synced directory.
#[derive(Debug, Clone)]
pub struct LocalFolderTransport {
    root_dir: PathBuf,
}

impl LocalFolderTransport {
    /// Creates a folder transport rooted at `root_dir` (creating the directory on first push).
    #[must_use]
    pub fn new(root_dir: PathBuf) -> Self {
        Self { root_dir }
    }

    /// Returns the configured directory path.
    #[must_use]
    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }
}

impl SyncTransport for LocalFolderTransport {
    fn transport_kind(&self) -> SyncTransportKind {
        SyncTransportKind::LocalFolder
    }

    fn push_envelope(&self, device_id: &str, envelope: &SyncEnvelope) -> Result<String, SyncError> {
        fs::create_dir_all(&self.root_dir).map_err(|err| SyncError::Transport(err.to_string()))?;
        let filename = format_envelope_filename(device_id, envelope.lamport_clock);
        let target = self.root_dir.join(&filename);
        let tmp = self.root_dir.join(format!("{filename}.tmp"));
        let wire = envelope.to_wire_bytes();
        fs::write(&tmp, &wire).map_err(|err| SyncError::Transport(err.to_string()))?;
        fs::rename(&tmp, &target).map_err(|err| SyncError::Transport(err.to_string()))?;
        Ok(filename)
    }

    fn list_envelopes(&self) -> Result<Vec<RemoteEnvelopeRef>, SyncError> {
        if !self.root_dir.exists() {
            return Ok(Vec::new());
        }
        let entries =
            fs::read_dir(&self.root_dir).map_err(|err| SyncError::Transport(err.to_string()))?;
        let mut refs = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|err| SyncError::Transport(err.to_string()))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".ecsp") && entry.path().is_file() {
                refs.push(parse_envelope_ref(&name));
            }
        }
        refs.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(refs)
    }

    fn fetch_envelope(&self, remote_id: &str) -> Result<SyncEnvelope, SyncError> {
        validate_safe_envelope_id(remote_id)?;
        let path = self.root_dir.join(remote_id);
        let bytes = fs::read(&path).map_err(|err| SyncError::Transport(err.to_string()))?;
        SyncEnvelope::from_wire_bytes(&bytes)
    }
}

// -------------------------------------------------------------------------
// 2. WebDAV HTTP Transport
// -------------------------------------------------------------------------

/// Optional HTTP Basic credentials for a WebDAV endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebDavCredentials {
    /// WebDAV account username.
    pub username: String,
    /// WebDAV account password or app token.
    pub password: String,
}

/// WebDAV transport uploading and fetching `.ecsp` envelopes over HTTP(S).
#[derive(Debug, Clone)]
pub struct WebDavTransport {
    base_url: String,
    credentials: Option<WebDavCredentials>,
}

impl WebDavTransport {
    /// Creates a new WebDAV transport targeting `base_url` (for example `https://dav.example/ecclesiatube`).
    ///
    /// # Errors
    /// Returns [`SyncError::InvalidConfig`] if `base_url` is not an `http://` or `https://` URL.
    pub fn try_new(
        base_url: impl Into<String>,
        credentials: Option<WebDavCredentials>,
    ) -> Result<Self, SyncError> {
        let base_url = base_url.into().trim().trim_end_matches('/').to_owned();
        if !(base_url.starts_with("https://") || base_url.starts_with("http://")) {
            return Err(SyncError::InvalidConfig(
                "WebDAV URL must start with https:// or http://".to_owned(),
            ));
        }
        Ok(Self {
            base_url,
            credentials,
        })
    }

    fn auth_header(&self) -> Option<String> {
        self.credentials.as_ref().map(|creds| {
            let token = STANDARD.encode(format!("{}:{}", creds.username, creds.password));
            format!("Basic {token}")
        })
    }
}

impl SyncTransport for WebDavTransport {
    fn transport_kind(&self) -> SyncTransportKind {
        SyncTransportKind::WebDav
    }

    fn push_envelope(&self, device_id: &str, envelope: &SyncEnvelope) -> Result<String, SyncError> {
        let filename = format_envelope_filename(device_id, envelope.lamport_clock);
        let url = format!("{}/{filename}", self.base_url);
        let wire = envelope.to_wire_bytes();
        let mut req = ureq::put(&url).header("Content-Type", "application/octet-stream");
        if let Some(auth) = self.auth_header() {
            req = req.header("Authorization", &auth);
        }
        let response = req
            .send(&wire[..])
            .map_err(|err| SyncError::Transport(err.to_string()))?;
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(SyncError::Transport(format!(
                "WebDAV PUT failed with HTTP {status}"
            )));
        }
        Ok(filename)
    }

    fn list_envelopes(&self) -> Result<Vec<RemoteEnvelopeRef>, SyncError> {
        let url = format!("{}/", self.base_url);
        let mut req = ureq::get(&url);
        if let Some(auth) = self.auth_header() {
            req = req.header("Authorization", &auth);
        }
        let mut response = req
            .call()
            .map_err(|err| SyncError::Transport(err.to_string()))?;
        let body = response
            .body_mut()
            .read_to_string()
            .map_err(|err| SyncError::Transport(err.to_string()))?;
        Ok(extract_ecsp_refs_from_listing(&body))
    }

    fn fetch_envelope(&self, remote_id: &str) -> Result<SyncEnvelope, SyncError> {
        validate_safe_envelope_id(remote_id)?;
        let url = format!("{}/{remote_id}", self.base_url);
        let mut req = ureq::get(&url);
        if let Some(auth) = self.auth_header() {
            req = req.header("Authorization", &auth);
        }
        let mut response = req
            .call()
            .map_err(|err| SyncError::Transport(err.to_string()))?;
        let bytes = response
            .body_mut()
            .read_to_vec()
            .map_err(|err| SyncError::Transport(err.to_string()))?;
        SyncEnvelope::from_wire_bytes(&bytes)
    }
}

// -------------------------------------------------------------------------
// 3. Direct LAN Peer TCP Transport & Listener
// -------------------------------------------------------------------------

const LAN_CMD_PUSH: u8 = 1;
const LAN_CMD_LIST: u8 = 2;
const LAN_CMD_FETCH: u8 = 3;
const LAN_STATUS_OK: u8 = 0;

/// Direct local-network TCP transport exchanging encrypted ECSP v1 envelopes with a peer.
#[derive(Debug, Clone)]
pub struct LanPeerTransport {
    peer_addr: SocketAddr,
    timeout: Duration,
}

impl LanPeerTransport {
    /// Connects to a LAN sync peer listening on `peer_addr`.
    #[must_use]
    pub const fn new(peer_addr: SocketAddr) -> Self {
        Self {
            peer_addr,
            timeout: Duration::from_secs(10),
        }
    }

    fn connect(&self) -> Result<TcpStream, SyncError> {
        let stream = TcpStream::connect_timeout(&self.peer_addr, self.timeout)
            .map_err(|err| SyncError::Transport(err.to_string()))?;
        stream
            .set_read_timeout(Some(self.timeout))
            .map_err(|err| SyncError::Transport(err.to_string()))?;
        stream
            .set_write_timeout(Some(self.timeout))
            .map_err(|err| SyncError::Transport(err.to_string()))?;
        Ok(stream)
    }
}

impl SyncTransport for LanPeerTransport {
    fn transport_kind(&self) -> SyncTransportKind {
        SyncTransportKind::LanPeer
    }

    fn push_envelope(&self, device_id: &str, envelope: &SyncEnvelope) -> Result<String, SyncError> {
        let filename = format_envelope_filename(device_id, envelope.lamport_clock);
        let wire = envelope.to_wire_bytes();
        let mut stream = self.connect()?;
        write_lan_frame(&mut stream, LAN_CMD_PUSH, filename.as_bytes(), &wire)?;
        let (status, _) = read_lan_response(&mut stream)?;
        if status != LAN_STATUS_OK {
            return Err(SyncError::Transport(format!(
                "LAN peer rejected envelope push (status {status})"
            )));
        }
        Ok(filename)
    }

    fn list_envelopes(&self) -> Result<Vec<RemoteEnvelopeRef>, SyncError> {
        let mut stream = self.connect()?;
        write_lan_frame(&mut stream, LAN_CMD_LIST, &[], &[])?;
        let (status, payload) = read_lan_response(&mut stream)?;
        if status != LAN_STATUS_OK {
            return Err(SyncError::Transport(format!(
                "LAN peer list failed (status {status})"
            )));
        }
        let names: Vec<String> = serde_json::from_slice(&payload)
            .map_err(|err| SyncError::Serialization(err.to_string()))?;
        Ok(names.iter().map(|n| parse_envelope_ref(n)).collect())
    }

    fn fetch_envelope(&self, remote_id: &str) -> Result<SyncEnvelope, SyncError> {
        validate_safe_envelope_id(remote_id)?;
        let mut stream = self.connect()?;
        write_lan_frame(&mut stream, LAN_CMD_FETCH, remote_id.as_bytes(), &[])?;
        let (status, payload) = read_lan_response(&mut stream)?;
        if status != LAN_STATUS_OK {
            return Err(SyncError::Transport(format!(
                "LAN peer fetch failed (status {status})"
            )));
        }
        SyncEnvelope::from_wire_bytes(&payload)
    }
}

/// Lightweight LAN peer mailbox listener storing opaque encrypted ECSP v1 envelopes in memory.
#[derive(Debug)]
pub struct LanPeerListener {
    listener: TcpListener,
    envelopes: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
}

impl LanPeerListener {
    /// Binds a LAN sync listener to `addr` (pass `127.0.0.1:0` for an ephemeral port).
    ///
    /// # Errors
    /// Returns [`SyncError::Transport`] if binding the TCP socket fails.
    pub fn bind(addr: SocketAddr) -> Result<Self, SyncError> {
        let listener =
            TcpListener::bind(addr).map_err(|err| SyncError::Transport(err.to_string()))?;
        Ok(Self {
            listener,
            envelopes: Arc::new(Mutex::new(BTreeMap::new())),
        })
    }

    /// Returns the actual bound local socket address.
    ///
    /// # Errors
    /// Returns [`SyncError::Transport`] if querying the local address fails.
    pub fn local_addr(&self) -> Result<SocketAddr, SyncError> {
        self.listener
            .local_addr()
            .map_err(|err| SyncError::Transport(err.to_string()))
    }

    /// Accepts and handles exactly one LAN sync peer request.
    ///
    /// # Errors
    /// Returns [`SyncError::Transport`] on socket or framing error.
    pub fn handle_one(&self) -> Result<(), SyncError> {
        let (mut stream, _) = self
            .listener
            .accept()
            .map_err(|err| SyncError::Transport(err.to_string()))?;
        let (cmd, key_bytes, body) = read_lan_request(&mut stream)?;
        let key =
            String::from_utf8(key_bytes).map_err(|err| SyncError::Transport(err.to_string()))?;
        match cmd {
            LAN_CMD_PUSH => {
                validate_safe_envelope_id(&key)?;
                let mut guard = self
                    .envelopes
                    .lock()
                    .map_err(|_| SyncError::Transport("peer store lock poisoned".to_owned()))?;
                guard.insert(key, body);
                write_lan_response(&mut stream, LAN_STATUS_OK, &[])?;
            }
            LAN_CMD_LIST => {
                let guard = self
                    .envelopes
                    .lock()
                    .map_err(|_| SyncError::Transport("peer store lock poisoned".to_owned()))?;
                let names: Vec<String> = guard.keys().cloned().collect();
                let payload = serde_json::to_vec(&names)
                    .map_err(|err| SyncError::Serialization(err.to_string()))?;
                write_lan_response(&mut stream, LAN_STATUS_OK, &payload)?;
            }
            LAN_CMD_FETCH => {
                let guard = self
                    .envelopes
                    .lock()
                    .map_err(|_| SyncError::Transport("peer store lock poisoned".to_owned()))?;
                match guard.get(&key) {
                    Some(wire) => write_lan_response(&mut stream, LAN_STATUS_OK, wire)?,
                    None => write_lan_response(&mut stream, 4, &[])?,
                }
            }
            _ => {
                write_lan_response(&mut stream, 2, &[])?;
            }
        }
        Ok(())
    }
}

fn write_lan_frame(
    stream: &mut TcpStream,
    cmd: u8,
    key: &[u8],
    body: &[u8],
) -> Result<(), SyncError> {
    let key_len =
        u16::try_from(key.len()).map_err(|_| SyncError::Transport("key too long".to_owned()))?;
    let body_len = u32::try_from(body.len())
        .map_err(|_| SyncError::Transport("payload too long".to_owned()))?;
    let mut header = [0u8; 7];
    header[0] = cmd;
    header[1..3].copy_from_slice(&key_len.to_be_bytes());
    header[3..7].copy_from_slice(&body_len.to_be_bytes());
    stream
        .write_all(&header)
        .map_err(|err| SyncError::Transport(err.to_string()))?;
    stream
        .write_all(key)
        .map_err(|err| SyncError::Transport(err.to_string()))?;
    stream
        .write_all(body)
        .map_err(|err| SyncError::Transport(err.to_string()))?;
    stream
        .flush()
        .map_err(|err| SyncError::Transport(err.to_string()))?;
    Ok(())
}

fn read_lan_request(stream: &mut TcpStream) -> Result<(u8, Vec<u8>, Vec<u8>), SyncError> {
    let mut header = [0u8; 7];
    stream
        .read_exact(&mut header)
        .map_err(|err| SyncError::Transport(err.to_string()))?;
    let cmd = header[0];
    let key_len = usize::from(u16::from_be_bytes([header[1], header[2]]));
    let body_len = usize::try_from(u32::from_be_bytes([
        header[3], header[4], header[5], header[6],
    ]))
    .map_err(|_| SyncError::Transport("invalid LAN payload length".to_owned()))?;
    if body_len > 64 * 1024 * 1024 {
        return Err(SyncError::Transport("LAN payload exceeds limit".to_owned()));
    }
    let mut key = vec![0u8; key_len];
    stream
        .read_exact(&mut key)
        .map_err(|err| SyncError::Transport(err.to_string()))?;
    let mut body = vec![0u8; body_len];
    stream
        .read_exact(&mut body)
        .map_err(|err| SyncError::Transport(err.to_string()))?;
    Ok((cmd, key, body))
}

fn write_lan_response(stream: &mut TcpStream, status: u8, payload: &[u8]) -> Result<(), SyncError> {
    let len = u32::try_from(payload.len())
        .map_err(|_| SyncError::Transport("response too large".to_owned()))?;
    let mut header = [0u8; 5];
    header[0] = status;
    header[1..5].copy_from_slice(&len.to_be_bytes());
    stream
        .write_all(&header)
        .map_err(|err| SyncError::Transport(err.to_string()))?;
    stream
        .write_all(payload)
        .map_err(|err| SyncError::Transport(err.to_string()))?;
    stream
        .flush()
        .map_err(|err| SyncError::Transport(err.to_string()))?;
    Ok(())
}

fn read_lan_response(stream: &mut TcpStream) -> Result<(u8, Vec<u8>), SyncError> {
    let mut header = [0u8; 5];
    stream
        .read_exact(&mut header)
        .map_err(|err| SyncError::Transport(err.to_string()))?;
    let status = header[0];
    let len = usize::try_from(u32::from_be_bytes([
        header[1], header[2], header[3], header[4],
    ]))
    .map_err(|_| SyncError::Transport("invalid response length".to_owned()))?;
    if len > 64 * 1024 * 1024 {
        return Err(SyncError::Transport(
            "LAN response exceeds limit".to_owned(),
        ));
    }
    let mut payload = vec![0u8; len];
    stream
        .read_exact(&mut payload)
        .map_err(|err| SyncError::Transport(err.to_string()))?;
    Ok((status, payload))
}

fn format_envelope_filename(device_id: &str, lamport_clock: u64) -> String {
    let sanitized: String = device_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let label = if sanitized.is_empty() {
        "device".to_owned()
    } else {
        sanitized
    };
    format!("{label}__{lamport_clock:020}.ecsp")
}

fn parse_envelope_ref(name: &str) -> RemoteEnvelopeRef {
    let stem = name.strip_suffix(".ecsp").unwrap_or(name);
    if let Some((dev, clock_str)) = stem.rsplit_once("__") {
        RemoteEnvelopeRef {
            id: name.to_owned(),
            device_id: Some(dev.to_owned()),
            lamport_clock: clock_str.parse::<u64>().ok(),
        }
    } else {
        RemoteEnvelopeRef {
            id: name.to_owned(),
            device_id: None,
            lamport_clock: None,
        }
    }
}

fn validate_safe_envelope_id(id: &str) -> Result<(), SyncError> {
    if id.is_empty()
        || !id.ends_with(".ecsp")
        || id.contains("..")
        || id.contains('/')
        || id.contains('\\')
    {
        return Err(SyncError::Transport(format!("unsafe envelope id: `{id}`")));
    }
    Ok(())
}

fn extract_ecsp_refs_from_listing(body: &str) -> Vec<RemoteEnvelopeRef> {
    let mut seen = std::collections::BTreeSet::new();
    let is_delim = |c: char| matches!(c, '"' | '\'' | '<' | '>' | ' ' | '\n' | '\r' | '\t');
    for token in body.split(is_delim) {
        let trimmed = token.trim();
        let candidate = trimmed.rsplit('/').next().unwrap_or(trimmed);
        if candidate.ends_with(".ecsp")
            && !candidate.contains("..")
            && !candidate.contains('\\')
            && candidate.len() > 5
        {
            seen.insert(candidate.to_owned());
        }
    }
    seen.into_iter().map(|id| parse_envelope_ref(&id)).collect()
}
