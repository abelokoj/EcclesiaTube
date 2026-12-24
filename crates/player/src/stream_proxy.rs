//! Ultra-low-latency in-process loopback HTTP/1.1 range-chunking proxy (`127.0.0.1:0`) for
//! `libmpv` with true zero-buffer 16 KiB streaming, pinned 256 KiB MP4 headers, a 16 MiB
//! per-session LRU chunk cache, fast 256 KiB seek-burst chunks, and a bounded 2-chunk background
//! read-ahead prefetch pipeline.
//!
//! Design goals for instant startup and instant click-to-seek:
//! - Skips `HEAD` / `0-0` discovery round-trips whenever `clen=<bytes>` is present in the URL.
//! - Keeps each stream's initial `0..256 KiB` header (`ftyp`/`moov`/`sidx`) pinned in RAM and
//!   retains up to 16 MiB of recently streamed chunks per session so re-reading index atoms or
//!   scrubbing inside cached regions hits pure RAM in 0 ms.
//! - On any cache miss (startup or uncached seek), immediately streams the first 256 KiB burst
//!   directly to `libmpv`'s `TCP_NODELAY` socket in 16 KiB slices as packets arrive (zero full-chunk
//!   buffering before byte 0!) while simultaneously prefetching subsequent 1 MiB video / 256 KiB
//!   audio chunks in parallel over a pooled keep-alive `ureq::Agent`.

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::PlayerCoordinatorError;

/// Bounded upstream range chunk size for steady sequential video reads (2 MiB).
pub const DEFAULT_PROXY_CHUNK_BYTES: u64 = 2 * 1024 * 1024;

/// High-bitrate steady range chunk size (4 MiB) used automatically for large 4K/HDR streams
/// (`clen >= 64 MiB`), with automatic step-down on HTTP 403.
pub const HIGH_BITRATE_VIDEO_CHUNK_BYTES: u64 = 4 * 1024 * 1024;

/// Minimum stream content length (`64 MiB`) that activates [`HIGH_BITRATE_VIDEO_CHUNK_BYTES`].
const HIGH_BITRATE_STREAM_MIN_BYTES: u64 = 64 * 1024 * 1024;

/// Bounded upstream range chunk size for audio streams (256 KiB; iOS audio CDN rejects > 512 KiB).
pub const DEFAULT_AUDIO_PROXY_CHUNK_BYTES: u64 = 256 * 1024;

/// Fast initial burst chunk size on any new connection or seek miss (512 KiB for video, capped by
/// stream chunk size so audio stays 256 KiB) for minimal TTFB and single-RTT 4K header delivery.
pub const INITIAL_BURST_CHUNK_BYTES: u64 = 512 * 1024;

/// Maximum per-stream pinned initial header length (`0..512 KiB` MP4 `moov`/`sidx` atoms).
pub const PINNED_HEADER_MAX_BYTES: usize = 512 * 1024;

/// Maximum per-session bounded in-memory LRU chunk cache size (48 MiB for smooth 4K + audio).
pub const SESSION_CACHE_MAX_BYTES: usize = 48 * 1024 * 1024;

/// Maximum prefetched chunks held in flight per active TCP stream.
const PREFETCH_QUEUE_CHUNKS: usize = 4;

/// Zero-buffer streaming pipe slice size (16 KiB) for instant byte-0 delivery & rapid seek cancel.
const STREAM_IO_SLICE_BYTES: usize = 16 * 1024;

/// Cached byte block stored in [`SessionChunkCache`].
struct CacheBlock {
    stream_id: u64,
    start: u64,
    data: Arc<Vec<u8>>,
}

/// Bounded per-session LRU chunk cache supporting arbitrary-offset slice hits inside cached chunks.
struct SessionChunkCache {
    max_bytes: usize,
    total_bytes: usize,
    entries: VecDeque<CacheBlock>,
}

impl SessionChunkCache {
    fn new(max_bytes: usize) -> Self {
        Self {
            max_bytes,
            total_bytes: 0,
            entries: VecDeque::new(),
        }
    }

    fn lookup(&mut self, stream_id: u64, offset: u64) -> Option<(Arc<Vec<u8>>, usize, usize)> {
        let idx = self.entries.iter().rposition(|block| {
            block.stream_id == stream_id
                && block.start <= offset
                && offset < block.start.saturating_add(block.data.len() as u64)
        })?;

        let block = self.entries.remove(idx)?;
        let rel_offset = (offset - block.start) as usize;
        let avail_len = block.data.len().saturating_sub(rel_offset);
        let data = Arc::clone(&block.data);
        self.entries.push_back(block);
        (avail_len > 0).then_some((data, rel_offset, avail_len))
    }

    fn insert(&mut self, stream_id: u64, start: u64, data: Arc<Vec<u8>>) {
        let len = data.len();
        if len == 0 || len > self.max_bytes {
            return;
        }
        if let Some(existing_idx) = self
            .entries
            .iter()
            .position(|b| b.stream_id == stream_id && b.start == start)
        {
            if let Some(existing) = self.entries.get(existing_idx)
                && existing.data.len() >= len
            {
                if let Some(moved) = self.entries.remove(existing_idx) {
                    self.entries.push_back(moved);
                }
                return;
            }
            if let Some(removed) = self.entries.remove(existing_idx) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.data.len());
            }
        }
        while self.total_bytes.saturating_add(len) > self.max_bytes {
            let Some(evicted) = self.entries.pop_front() else {
                self.total_bytes = 0;
                break;
            };
            self.total_bytes = self.total_bytes.saturating_sub(evicted.data.len());
        }
        self.total_bytes = self.total_bytes.saturating_add(len);
        self.entries.push_back(CacheBlock {
            stream_id,
            start,
            data,
        });
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.total_bytes = 0;
    }
}

/// Zero-copy slice yielded by the background read-ahead prefetch pipeline.
struct PrefetchSlice {
    data: Arc<Vec<u8>>,
    offset: usize,
    len: usize,
}

impl PrefetchSlice {
    fn as_slice(&self) -> &[u8] {
        let end = self.offset.saturating_add(self.len).min(self.data.len());
        &self.data[self.offset..end]
    }
}

/// Registered upstream stream served via a short-lived local token URL.
struct RegisteredStream {
    stream_id: u64,
    generation: u64,
    upstream_url: String,
    user_agent: Option<String>,
    chunk_bytes: u64,
    content_type: Mutex<String>,
    total_len: Mutex<Option<u64>>,
    pinned_header: Mutex<Option<Arc<Vec<u8>>>>,
}

struct ProxyShared {
    agent: ureq::Agent,
    chunk_bytes: u64,
    shutdown: AtomicBool,
    generation: AtomicU64,
    next_id: AtomicU64,
    routes: Mutex<HashMap<String, Arc<RegisteredStream>>>,
    cache: Mutex<SessionChunkCache>,
}

/// In-process loopback range-chunking HTTP server bound exclusively to `127.0.0.1:0`.
pub struct StreamProxy {
    addr: SocketAddr,
    shared: Arc<ProxyShared>,
    accept_thread: Mutex<Option<JoinHandle<()>>>,
}

impl std::fmt::Debug for StreamProxy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamProxy")
            .field("addr", &self.addr)
            .field(
                "generation",
                &self.shared.generation.load(Ordering::Relaxed),
            )
            .finish()
    }
}

impl StreamProxy {
    /// Starts a new loopback [`StreamProxy`] listening on an ephemeral `127.0.0.1` port.
    ///
    /// # Errors
    /// Returns [`PlayerCoordinatorError::StreamProxy`] if binding the loopback socket or
    /// constructing the HTTP client fails.
    pub fn start(proxy_url: Option<&str>) -> Result<Self, PlayerCoordinatorError> {
        Self::start_with_chunk_size(proxy_url, DEFAULT_PROXY_CHUNK_BYTES)
    }

    /// Starts a new loopback [`StreamProxy`] using an explicit upstream chunk size in bytes.
    ///
    /// # Errors
    /// Returns [`PlayerCoordinatorError::StreamProxy`] if binding the socket or configuring the
    /// HTTP client fails.
    pub fn start_with_chunk_size(
        proxy_url: Option<&str>,
        chunk_bytes: u64,
    ) -> Result<Self, PlayerCoordinatorError> {
        let listener = TcpListener::bind("127.0.0.1:0").map_err(|err| {
            PlayerCoordinatorError::StreamProxy(format!("bind 127.0.0.1:0 failed: {err}"))
        })?;
        let addr = listener.local_addr().map_err(|err| {
            PlayerCoordinatorError::StreamProxy(format!("local_addr failed: {err}"))
        })?;

        let mut cfg_builder = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(4)))
            .timeout_recv_response(Some(Duration::from_secs(12)))
            .timeout_per_read(Some(Duration::from_secs(15)))
            .max_idle_connections(24)
            .max_idle_connections_per_host(8)
            .http_status_as_error(false);

        if let Some(raw_proxy) = proxy_url.map(str::trim).filter(|p| !p.is_empty()) {
            let proxy = ureq::Proxy::new(raw_proxy).map_err(|err| {
                PlayerCoordinatorError::StreamProxy(format!(
                    "invalid upstream proxy `{raw_proxy}`: {err}"
                ))
            })?;
            cfg_builder = cfg_builder.proxy(Some(proxy));
        }

        let agent = ureq::Agent::new_with_config(cfg_builder.build());
        let shared = Arc::new(ProxyShared {
            agent,
            chunk_bytes: chunk_bytes.max(4096),
            shutdown: AtomicBool::new(false),
            generation: AtomicU64::new(1),
            next_id: AtomicU64::new(1),
            routes: Mutex::new(HashMap::new()),
            cache: Mutex::new(SessionChunkCache::new(SESSION_CACHE_MAX_BYTES)),
        });

        let accept_shared = Arc::clone(&shared);
        let handle = thread::Builder::new()
            .name("ecclesiatube-stream-proxy".to_owned())
            .spawn(move || accept_loop(listener, accept_shared))
            .map_err(|err| {
                PlayerCoordinatorError::StreamProxy(format!("spawn proxy thread failed: {err}"))
            })?;

        Ok(Self {
            addr,
            shared,
            accept_thread: Mutex::new(Some(handle)),
        })
    }

    /// Returns the local `127.0.0.1:<port>` address bound by this proxy.
    #[must_use]
    pub const fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    /// Advances the active session generation, purges the in-memory chunk cache, and clears all
    /// prior stream tokens so in-flight upstream transfers for the previous video cancel immediately.
    pub fn reset_session(&self) -> u64 {
        let next_gen = self.shared.generation.fetch_add(1, Ordering::AcqRel) + 1;
        if let Ok(mut routes) = self.shared.routes.lock() {
            routes.clear();
        }
        if let Ok(mut cache) = self.shared.cache.lock() {
            cache.clear();
        }
        next_gen
    }

    /// Registers `upstream_url` in the current session and returns its loopback HTTP URL for
    /// `libmpv` (`http://127.0.0.1:<port>/stream/<token>`).
    #[must_use]
    pub fn register_stream(
        &self,
        upstream_url: String,
        user_agent: Option<String>,
        content_type: Option<String>,
    ) -> String {
        let generation = self.shared.generation.load(Ordering::Acquire);
        let seq = self.shared.next_id.fetch_add(1, Ordering::Relaxed);
        let token = format!("g{generation}-s{seq}");

        let initial_len = extract_clen_query_param(&upstream_url);
        let mime = content_type
            .as_deref()
            .and_then(|raw| raw.split(';').next())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("application/octet-stream")
            .to_owned();

        let is_audio = mime.to_ascii_lowercase().starts_with("audio/")
            || upstream_url.to_ascii_lowercase().contains("mime=audio");
        let stream_chunk_bytes = if is_audio {
            self.shared.chunk_bytes.min(DEFAULT_AUDIO_PROXY_CHUNK_BYTES)
        } else if self.shared.chunk_bytes >= 1024 * 1024
            && initial_len.is_some_and(|len| len >= HIGH_BITRATE_STREAM_MIN_BYTES)
        {
            self.shared.chunk_bytes.max(HIGH_BITRATE_VIDEO_CHUNK_BYTES)
        } else {
            self.shared.chunk_bytes
        };

        let entry = Arc::new(RegisteredStream {
            stream_id: seq,
            generation,
            upstream_url,
            user_agent: user_agent
                .map(|ua| ua.trim().to_owned())
                .filter(|ua| !ua.is_empty()),
            chunk_bytes: stream_chunk_bytes.max(4096),
            content_type: Mutex::new(mime),
            total_len: Mutex::new(initial_len),
            pinned_header: Mutex::new(None),
        });

        if let Ok(mut routes) = self.shared.routes.lock() {
            routes.insert(token.clone(), entry);
        }

        format!("http://{}/stream/{token}", self.addr)
    }

    /// Spawns a non-blocking background fetch that pins the initial header chunk (`0..burst`) for
    /// a registered loopback stream URL so `libmpv`'s `loadfile` reads container headers from RAM
    /// in 0 ms (crucial for parallel 4K video + audio startup).
    pub fn prewarm_stream_header(&self, local_url: &str) {
        let Some((_, token)) = local_url.rsplit_once("/stream/") else {
            return;
        };
        let token = token.split('?').next().unwrap_or(token);
        let entry = self
            .shared
            .routes
            .lock()
            .ok()
            .and_then(|routes| routes.get(token).cloned());
        let Some(entry) = entry else {
            return;
        };
        let shared = Arc::clone(&self.shared);
        let _ = thread::Builder::new()
            .name("ecclesiatube-proxy-prewarm".to_owned())
            .spawn(move || {
                prewarm_entry_header(&shared, &entry);
            });
    }

    /// Stops accepting new connections, cancels active chunk streams, frees the chunk cache, and
    /// joins the accept loop.
    pub fn shutdown(&self) {
        if self.shared.shutdown.swap(true, Ordering::AcqRel) {
            return;
        }
        self.reset_session();
        // Wake the blocking `TcpListener::accept()` call cleanly.
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(200));
        if let Ok(mut guard) = self.accept_thread.lock()
            && let Some(handle) = guard.take()
        {
            let _ = handle.join();
        }
    }
}

impl Drop for StreamProxy {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn accept_loop(listener: TcpListener, shared: Arc<ProxyShared>) {
    for incoming in listener.incoming() {
        if shared.shutdown.load(Ordering::Acquire) {
            break;
        }
        let Ok(stream) = incoming else {
            if shared.shutdown.load(Ordering::Acquire) {
                break;
            }
            continue;
        };
        if shared.shutdown.load(Ordering::Acquire) {
            break;
        }
        let conn_shared = Arc::clone(&shared);
        let _ = thread::Builder::new()
            .name("ecclesiatube-proxy-conn".to_owned())
            .spawn(move || {
                handle_client_connection(stream, conn_shared);
            });
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClientRange {
    /// No `Range` header was supplied (`GET` wants full representation).
    None,
    /// `bytes=start-` (from `start` to EOF).
    From(u64),
    /// `bytes=start-end` (inclusive).
    Bounds(u64, u64),
    /// `bytes=-suffix` (last `suffix` bytes).
    Suffix(u64),
    /// Malformed range header.
    Invalid,
}

/// Parses an HTTP `Range` request header (`bytes=start-end`, `bytes=start-`, `bytes=-suffix`).
fn parse_range_header(raw: &str) -> ClientRange {
    let trimmed = raw.trim();
    let Some(rest) = trimmed
        .strip_prefix("bytes=")
        .or_else(|| trimmed.strip_prefix("BYTES="))
    else {
        return ClientRange::Invalid;
    };
    let first = rest.split(',').next().unwrap_or("").trim();
    let Some((start_s, end_s)) = first.split_once('-') else {
        return ClientRange::Invalid;
    };
    let start_s = start_s.trim();
    let end_s = end_s.trim();
    if start_s.is_empty() {
        return match end_s.parse::<u64>() {
            Ok(suffix) if suffix > 0 => ClientRange::Suffix(suffix),
            _ => ClientRange::Invalid,
        };
    }
    let Ok(start) = start_s.parse::<u64>() else {
        return ClientRange::Invalid;
    };
    if end_s.is_empty() {
        ClientRange::From(start)
    } else {
        match end_s.parse::<u64>() {
            Ok(end) if end >= start => ClientRange::Bounds(start, end),
            _ => ClientRange::Invalid,
        }
    }
}

/// Parses total resource byte length from a `Content-Range: bytes start-end/total` header.
pub(crate) fn parse_content_range_total(header_value: &str) -> Option<u64> {
    let (_, total_part) = header_value.rsplit_once('/')?;
    let trimmed = total_part.trim();
    if trimmed == "*" {
        return None;
    }
    trimmed.parse::<u64>().ok()
}

/// Extracts YouTube's exact `clen=<bytes>` query parameter when present to avoid a discovery probe.
#[must_use]
pub fn extract_clen_query_param(url: &str) -> Option<u64> {
    let (_, query) = url.split_once('?')?;
    for pair in query.split('&') {
        let Some((key, val)) = pair.split_once('=') else {
            continue;
        };
        if key == "clen" {
            let clean = val.split('#').next().unwrap_or(val);
            if let Ok(len) = clean.parse::<u64>()
                && len > 0
            {
                return Some(len);
            }
        }
    }
    None
}

fn is_cancelled(shared: &ProxyShared, entry: &RegisteredStream) -> bool {
    shared.shutdown.load(Ordering::Acquire)
        || shared.generation.load(Ordering::Acquire) != entry.generation
}

fn lookup_cached_slice(
    shared: &ProxyShared,
    entry: &RegisteredStream,
    offset: u64,
    end: u64,
) -> Option<(Arc<Vec<u8>>, usize, usize)> {
    let max_wanted = end.saturating_sub(offset).saturating_add(1);
    if max_wanted == 0 {
        return None;
    }

    // 1. Check pinned initial 0..256 KiB header first (never evicted while video is active).
    if offset < PINNED_HEADER_MAX_BYTES as u64
        && let Ok(guard) = entry.pinned_header.lock()
        && let Some(ref header_bytes) = *guard
    {
        let rel = offset as usize;
        if rel < header_bytes.len() {
            let avail = header_bytes.len() - rel;
            let take = (avail as u64).min(max_wanted) as usize;
            if take > 0 {
                return Some((Arc::clone(header_bytes), rel, take));
            }
        }
    }

    // 2. Check the 16 MiB bounded session LRU chunk cache.
    if let Ok(mut cache) = shared.cache.lock()
        && let Some((data, rel, avail)) = cache.lookup(entry.stream_id, offset)
    {
        let take = (avail as u64).min(max_wanted) as usize;
        if take > 0 {
            return Some((data, rel, take));
        }
    }

    None
}

fn store_cached_chunk(shared: &ProxyShared, entry: &RegisteredStream, start: u64, bytes: Vec<u8>) {
    if bytes.is_empty() || is_cancelled(shared, entry) {
        return;
    }
    let shared_bytes = Arc::new(bytes);

    if start == 0 {
        let pin_len = shared_bytes.len().min(PINNED_HEADER_MAX_BYTES);
        if let Ok(mut pinned) = entry.pinned_header.lock() {
            let should_update = pinned.as_ref().is_none_or(|cur| cur.len() < pin_len);
            if should_update {
                if pin_len == shared_bytes.len() {
                    *pinned = Some(Arc::clone(&shared_bytes));
                } else {
                    *pinned = Some(Arc::new(shared_bytes[..pin_len].to_vec()));
                }
            }
        }
    }

    if let Ok(mut cache) = shared.cache.lock() {
        cache.insert(entry.stream_id, start, shared_bytes);
    }
}

fn prewarm_entry_header(shared: &ProxyShared, entry: &RegisteredStream) {
    if is_cancelled(shared, entry) {
        return;
    }
    let already_pinned = entry.pinned_header.lock().ok().is_some_and(|g| g.is_some());
    if already_pinned {
        return;
    }

    let burst = entry.chunk_bytes.min(INITIAL_BURST_CHUNK_BYTES);
    let max_end = entry
        .total_len
        .lock()
        .ok()
        .and_then(|g| *g)
        .filter(|&len| len > 0)
        .map_or(burst.saturating_sub(1), |len| {
            burst.min(len).saturating_sub(1)
        });
    let range_val = format!("bytes=0-{max_end}");

    let mut req = shared
        .agent
        .get(&entry.upstream_url)
        .header("Range", range_val.as_str())
        .header("Accept", "*/*");
    if let Some(ref ua) = entry.user_agent {
        req = req.header("User-Agent", ua.as_str());
    }
    let Ok(mut resp) = req.call() else {
        return;
    };
    let status = resp.status().as_u16();
    if status != 206 && status != 200 {
        return;
    }
    if status == 206
        && let Some(total) = resp
            .headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok())
            .and_then(parse_content_range_total)
        && total > 0
        && let Ok(mut g) = entry.total_len.lock()
        && g.is_none()
    {
        *g = Some(total);
    }

    let expected = (max_end + 1) as usize;
    let mut collected = Vec::with_capacity(expected.min(PINNED_HEADER_MAX_BYTES));
    let mut buf = [0u8; STREAM_IO_SLICE_BYTES];
    let mut reader = resp.body_mut().as_reader();
    while collected.len() < expected {
        if is_cancelled(shared, entry) {
            return;
        }
        let want = (expected - collected.len()).min(buf.len());
        match reader.read(&mut buf[..want]) {
            Ok(0) => break,
            Ok(n) => collected.extend_from_slice(&buf[..n]),
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    if !collected.is_empty() {
        store_cached_chunk(shared, entry, 0, collected);
    }
}

fn write_slices_to_client(
    stream: &mut TcpStream,
    shared: &ProxyShared,
    entry: &RegisteredStream,
    bytes: &[u8],
    flush_first: bool,
) -> bool {
    let mut written = 0;
    let mut flushed = false;
    while written < bytes.len() {
        if is_cancelled(shared, entry) {
            return false;
        }
        let slice_end = (written + STREAM_IO_SLICE_BYTES).min(bytes.len());
        if let Err(err) = stream.write_all(&bytes[written..slice_end]) {
            if !is_client_disconnect(&err) {
                log::debug!("stream proxy client write error: {err}");
            }
            return false;
        }
        if flush_first && !flushed {
            let _ = stream.flush();
            flushed = true;
        }
        written = slice_end;
    }
    true
}

fn handle_client_connection(mut stream: TcpStream, shared: Arc<ProxyShared>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
    let _ = stream.set_nodelay(true);

    let Ok(read_clone) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(read_clone);

    let mut request_line = String::new();
    if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
        return;
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let raw_target = parts.next().unwrap_or("");

    let mut range = ClientRange::None;
    for _ in 0..64 {
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    break;
                }
                if let Some((k, v)) = trimmed.split_once(':')
                    && k.trim().eq_ignore_ascii_case("range")
                {
                    range = parse_range_header(v);
                }
            }
        }
    }

    if method != "GET" && method != "HEAD" {
        write_simple_status(&mut stream, 405, "Method Not Allowed");
        return;
    }

    let path_only = raw_target.split('?').next().unwrap_or(raw_target);
    let Some(token) = path_only.strip_prefix("/stream/") else {
        write_simple_status(&mut stream, 404, "Not Found");
        return;
    };

    let entry = shared
        .routes
        .lock()
        .ok()
        .and_then(|routes| routes.get(token).cloned());
    let Some(entry) = entry else {
        write_simple_status(&mut stream, 404, "Not Found");
        return;
    };
    if is_cancelled(&shared, &entry) {
        write_simple_status(&mut stream, 410, "Gone");
        return;
    }

    if matches!(range, ClientRange::Invalid) {
        write_simple_status(&mut stream, 416, "Range Not Satisfiable");
        return;
    }

    let total_len = discover_total_length(&shared, &entry);
    let content_type = entry
        .content_type
        .lock()
        .map(|g| g.clone())
        .unwrap_or_else(|_| "application/octet-stream".to_owned());

    if method == "HEAD" {
        let mut header =
            format!("HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nAccept-Ranges: bytes\r\n");
        if let Some(total) = total_len {
            header.push_str(&format!("Content-Length: {total}\r\n"));
        }
        header.push_str("Connection: close\r\n\r\n");
        let _ = stream.write_all(header.as_bytes());
        let _ = stream.flush();
        return;
    }

    match total_len {
        Some(total) if total > 0 => {
            serve_known_length(&mut stream, &shared, &entry, &content_type, total, range);
        }
        _ => {
            serve_unknown_length(&mut stream, &shared, &entry, &content_type);
        }
    }
}

fn discover_total_length(shared: &ProxyShared, entry: &RegisteredStream) -> Option<u64> {
    if let Ok(guard) = entry.total_len.lock()
        && let Some(len) = *guard
    {
        return Some(len);
    }

    if is_cancelled(shared, entry) {
        return None;
    }

    // Use a 1-byte `Range: bytes=0-0` GET probe rather than HEAD, since video CDNs reliably
    // honor 1-byte range GETs with `Content-Range: bytes 0-0/<total>` even when HEAD is rejected.
    let mut req = shared
        .agent
        .get(&entry.upstream_url)
        .header("Range", "bytes=0-0")
        .header("Accept", "*/*");
    if let Some(ref ua) = entry.user_agent {
        req = req.header("User-Agent", ua.as_str());
    }

    let Ok(resp) = req.call() else {
        return None;
    };
    let status = resp.status().as_u16();
    if let Some(ct) = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(';').next())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && let Ok(mut guard) = entry.content_type.lock()
    {
        *guard = ct.to_owned();
    }

    let discovered = if status == 206 {
        resp.headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok())
            .and_then(parse_content_range_total)
    } else if status == 200 {
        resp.body().content_length()
    } else {
        None
    };

    if let Some(len) = discovered
        && len > 0
        && let Ok(mut guard) = entry.total_len.lock()
    {
        *guard = Some(len);
    }
    discovered
}

fn serve_known_length(
    stream: &mut TcpStream,
    shared: &Arc<ProxyShared>,
    entry: &Arc<RegisteredStream>,
    content_type: &str,
    total: u64,
    range: ClientRange,
) {
    let (is_partial, start, end) = match range {
        ClientRange::None => (false, 0_u64, total - 1),
        ClientRange::From(s) => {
            if s >= total {
                write_range_not_satisfiable(stream, total);
                return;
            }
            (true, s, total - 1)
        }
        ClientRange::Bounds(s, e) => {
            if s >= total {
                write_range_not_satisfiable(stream, total);
                return;
            }
            (true, s, e.min(total - 1))
        }
        ClientRange::Suffix(suffix) => {
            let s = total.saturating_sub(suffix);
            (true, s, total - 1)
        }
        ClientRange::Invalid => {
            write_range_not_satisfiable(stream, total);
            return;
        }
    };

    let content_len = end.saturating_sub(start).saturating_add(1);
    let header = if is_partial {
        format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Type: {content_type}\r\nAccept-Ranges: bytes\r\nContent-Range: bytes {start}-{end}/{total}\r\nContent-Length: {content_len}\r\nConnection: close\r\n\r\n"
        )
    } else {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nAccept-Ranges: bytes\r\nContent-Length: {content_len}\r\nConnection: close\r\n\r\n"
        )
    };

    if stream.write_all(header.as_bytes()).is_err() {
        return;
    }

    // 1. Drain any leading bytes already present in the pinned header or 16 MiB LRU cache (0 ms!).
    let mut cursor = start;
    let mut sent_any = false;
    while cursor <= end {
        let Some((data, rel, take)) = lookup_cached_slice(shared, entry, cursor, end) else {
            break;
        };
        if !write_slices_to_client(stream, shared, entry, &data[rel..rel + take], !sent_any) {
            return;
        }
        sent_any = true;
        cursor = cursor.saturating_add(take as u64);
    }

    if cursor > end {
        let _ = stream.flush();
        return;
    }

    // 2. On the first cache miss, stream a fast initial burst chunk (256 KiB cap) DIRECTLY to
    //    `libmpv` in 16 KiB slices as packets arrive (zero full-chunk buffering before byte 0!),
    //    while simultaneously overlapping a bounded 2-chunk prefetch pipeline for subsequent chunks.
    let burst_size = entry.chunk_bytes.min(INITIAL_BURST_CHUNK_BYTES);
    let first_end = cursor.saturating_add(burst_size.saturating_sub(1)).min(end);
    let prefetch_start = first_end.saturating_add(1);

    let conn_aborted = Arc::new(AtomicBool::new(false));
    let rx_opt = if prefetch_start <= end {
        let (tx, rx) = mpsc::sync_channel::<PrefetchSlice>(PREFETCH_QUEUE_CHUNKS);
        let prod_shared = Arc::clone(shared);
        let prod_entry = Arc::clone(entry);
        let prod_aborted = Arc::clone(&conn_aborted);
        thread::Builder::new()
            .name("ecclesiatube-proxy-prefetch".to_owned())
            .spawn(move || {
                prefetch_chunks_loop(
                    &prod_shared,
                    &prod_entry,
                    &prod_aborted,
                    prefetch_start,
                    end,
                    tx,
                );
            })
            .ok()
            .map(|_| rx)
    } else {
        None
    };

    match stream_single_chunk_zero_buffer(stream, shared, entry, cursor, first_end) {
        FirstChunkOutcome::Completed => {}
        FirstChunkOutcome::AbortedOrPartial => {
            conn_aborted.store(true, Ordering::Release);
            let _ = stream.flush();
            return;
        }
    }

    if prefetch_start > end {
        let _ = stream.flush();
        return;
    }

    let Some(rx) = rx_opt else {
        stream_chunks_direct(stream, shared, entry, prefetch_start, end);
        return;
    };

    for item in rx {
        if !write_slices_to_client(stream, shared, entry, item.as_slice(), false) {
            conn_aborted.store(true, Ordering::Release);
            return;
        }
    }

    conn_aborted.store(true, Ordering::Release);
    let _ = stream.flush();
}

enum FirstChunkOutcome {
    Completed,
    AbortedOrPartial,
}

/// Streams a single bounded upstream chunk directly to `stream` in 16 KiB slices as network bytes
/// arrive (zero full-chunk buffering before byte 0) while simultaneously populating the chunk cache.
fn stream_single_chunk_zero_buffer(
    stream: &mut TcpStream,
    shared: &ProxyShared,
    entry: &RegisteredStream,
    start: u64,
    chunk_end: u64,
) -> FirstChunkOutcome {
    if is_cancelled(shared, entry) {
        return FirstChunkOutcome::AbortedOrPartial;
    }

    let expected = chunk_end.saturating_sub(start).saturating_add(1);
    let range_val = format!("bytes={start}-{chunk_end}");

    let mut req = shared
        .agent
        .get(&entry.upstream_url)
        .header("Range", range_val.as_str())
        .header("Accept", "*/*");
    if let Some(ref ua) = entry.user_agent {
        req = req.header("User-Agent", ua.as_str());
    }

    let mut resp = match req.call() {
        Ok(resp) => resp,
        Err(err) => {
            log::debug!("stream proxy first-chunk error at {range_val}: {err}");
            return FirstChunkOutcome::AbortedOrPartial;
        }
    };

    let status = resp.status().as_u16();
    if status != 206 && status != 200 {
        log::debug!("stream proxy first-chunk returned HTTP {status} for {range_val}");
        return FirstChunkOutcome::AbortedOrPartial;
    }

    let mut to_skip = if status == 200 && start > 0 { start } else { 0 };
    let mut remaining = expected;
    let mut delivered = 0_u64;
    let mut cached = false;
    let mut collected =
        Vec::with_capacity((expected as usize).min(INITIAL_BURST_CHUNK_BYTES as usize));
    let mut buf = [0u8; STREAM_IO_SLICE_BYTES];
    let mut reader = resp.body_mut().as_reader();
    let mut flushed_first = false;

    while remaining > 0 {
        if is_cancelled(shared, entry) {
            return FirstChunkOutcome::AbortedOrPartial;
        }
        let max_read = if to_skip > 0 {
            (to_skip as usize).min(buf.len())
        } else {
            (remaining as usize).min(buf.len())
        };
        match reader.read(&mut buf[..max_read]) {
            Ok(0) => break,
            Ok(n) => {
                if to_skip > 0 {
                    let skipped = (n as u64).min(to_skip);
                    to_skip -= skipped;
                    continue;
                }
                collected.extend_from_slice(&buf[..n]);
                let n_u64 = n as u64;
                delivered = delivered.saturating_add(n_u64);
                remaining = remaining.saturating_sub(n_u64);
                // Publish into pinned_header & SessionChunkCache BEFORE writing the final slice
                // to the client socket so any immediate follow-up Range request hits 0ms RAM with
                // guaranteed happens-before ordering across threads and weak-memory CPUs.
                if remaining == 0 && !cached {
                    store_cached_chunk(shared, entry, start, std::mem::take(&mut collected));
                    cached = true;
                }
                if let Err(err) = stream.write_all(&buf[..n]) {
                    if !is_client_disconnect(&err) {
                        log::debug!("stream proxy first-chunk client write error: {err}");
                    }
                    return FirstChunkOutcome::AbortedOrPartial;
                }
                if !flushed_first {
                    let _ = stream.flush();
                    flushed_first = true;
                }
            }
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => {
                log::debug!("stream proxy first-chunk upstream read error: {err}");
                return FirstChunkOutcome::AbortedOrPartial;
            }
        }
    }

    if !cached && !collected.is_empty() {
        store_cached_chunk(shared, entry, start, collected);
    }

    if delivered == expected {
        FirstChunkOutcome::Completed
    } else {
        FirstChunkOutcome::AbortedOrPartial
    }
}

fn prefetch_chunks_loop(
    shared: &ProxyShared,
    entry: &RegisteredStream,
    conn_aborted: &AtomicBool,
    start: u64,
    end: u64,
    tx: mpsc::SyncSender<PrefetchSlice>,
) {
    let mut cursor = start;
    let mut active_chunk_bytes = entry.chunk_bytes;
    let mut read_buf = vec![0u8; STREAM_IO_SLICE_BYTES];

    while cursor <= end {
        if is_cancelled(shared, entry) || conn_aborted.load(Ordering::Acquire) {
            break;
        }

        // Serve zero-copy from RAM cache when a previously fetched block covers `cursor`.
        if let Some((data, rel, take)) = lookup_cached_slice(shared, entry, cursor, end) {
            if tx
                .send(PrefetchSlice {
                    data,
                    offset: rel,
                    len: take,
                })
                .is_err()
            {
                break;
            }
            cursor = cursor.saturating_add(take as u64);
            continue;
        }

        let chunk_end = cursor
            .saturating_add(active_chunk_bytes.saturating_sub(1))
            .min(end);
        let range_val = format!("bytes={cursor}-{chunk_end}");

        let mut req = shared
            .agent
            .get(&entry.upstream_url)
            .header("Range", range_val.as_str())
            .header("Accept", "*/*");
        if let Some(ref ua) = entry.user_agent {
            req = req.header("User-Agent", ua.as_str());
        }

        let mut resp = match req.call() {
            Ok(resp) => resp,
            Err(err) => {
                log::debug!("stream proxy prefetch chunk error at {range_val}: {err}");
                break;
            }
        };

        let status = resp.status().as_u16();
        if status == 403 && active_chunk_bytes > DEFAULT_AUDIO_PROXY_CHUNK_BYTES {
            active_chunk_bytes = (active_chunk_bytes / 2).max(DEFAULT_AUDIO_PROXY_CHUNK_BYTES);
            continue;
        }
        if status != 206 && status != 200 {
            log::debug!("stream proxy prefetch returned HTTP {status} for {range_val}");
            break;
        }

        let expected = chunk_end.saturating_sub(cursor).saturating_add(1);
        let mut to_skip = if status == 200 && cursor > 0 {
            cursor
        } else {
            0
        };
        let mut remaining = expected;
        let mut chunk_data = Vec::with_capacity((expected as usize).min(2 * 1024 * 1024));
        let mut reader = resp.body_mut().as_reader();

        while remaining > 0 {
            if is_cancelled(shared, entry) || conn_aborted.load(Ordering::Acquire) {
                return;
            }
            let max_read = if to_skip > 0 {
                (to_skip as usize).min(read_buf.len())
            } else {
                (remaining as usize).min(read_buf.len())
            };
            match reader.read(&mut read_buf[..max_read]) {
                Ok(0) => break,
                Ok(n) => {
                    if to_skip > 0 {
                        let skipped = (n as u64).min(to_skip);
                        to_skip -= skipped;
                        continue;
                    }
                    chunk_data.extend_from_slice(&read_buf[..n]);
                    remaining = remaining.saturating_sub(n as u64);
                }
                Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(err) => {
                    log::debug!("stream proxy prefetch read error: {err}");
                    return;
                }
            }
        }

        if chunk_data.is_empty() {
            break;
        }
        let chunk_len = chunk_data.len() as u64;
        let shared_chunk = Arc::new(chunk_data);
        if let Ok(mut cache) = shared.cache.lock() {
            cache.insert(entry.stream_id, cursor, Arc::clone(&shared_chunk));
        }
        let item = PrefetchSlice {
            data: shared_chunk,
            offset: 0,
            len: chunk_len as usize,
        };
        if tx.send(item).is_err() {
            // Consumer closed (client sought or disconnected).
            break;
        }
        cursor = cursor.saturating_add(chunk_len);
        if status == 200 {
            break;
        }
    }
}

fn stream_chunks_direct(
    stream: &mut TcpStream,
    shared: &ProxyShared,
    entry: &RegisteredStream,
    start: u64,
    end: u64,
) {
    let mut cursor = start;
    let mut active_chunk_bytes = entry.chunk_bytes;
    let mut buf = [0u8; STREAM_IO_SLICE_BYTES];

    while cursor <= end {
        if is_cancelled(shared, entry) {
            break;
        }
        if let Some((data, rel, take)) = lookup_cached_slice(shared, entry, cursor, end) {
            if !write_slices_to_client(stream, shared, entry, &data[rel..rel + take], false) {
                return;
            }
            cursor = cursor.saturating_add(take as u64);
            continue;
        }

        let chunk_end = cursor
            .saturating_add(active_chunk_bytes.saturating_sub(1))
            .min(end);
        let range_val = format!("bytes={cursor}-{chunk_end}");

        let mut req = shared
            .agent
            .get(&entry.upstream_url)
            .header("Range", range_val.as_str())
            .header("Accept", "*/*");
        if let Some(ref ua) = entry.user_agent {
            req = req.header("User-Agent", ua.as_str());
        }

        let mut resp = match req.call() {
            Ok(resp) => resp,
            Err(err) => {
                log::debug!("stream proxy upstream chunk error at {range_val}: {err}");
                break;
            }
        };

        let status = resp.status().as_u16();
        if status == 403 && active_chunk_bytes > DEFAULT_AUDIO_PROXY_CHUNK_BYTES {
            active_chunk_bytes = (active_chunk_bytes / 2).max(DEFAULT_AUDIO_PROXY_CHUNK_BYTES);
            continue;
        }
        if status != 206 && status != 200 {
            log::debug!("stream proxy upstream returned HTTP {status} for {range_val}");
            break;
        }

        let expected = chunk_end.saturating_sub(cursor).saturating_add(1);
        let mut to_skip = if status == 200 && cursor > 0 {
            cursor
        } else {
            0
        };
        let mut remaining_in_chunk = expected;
        let mut cached = false;
        let mut collected = Vec::with_capacity((expected as usize).min(2 * 1024 * 1024));
        let mut reader = resp.body_mut().as_reader();
        let mut chunk_written = 0_u64;

        while remaining_in_chunk > 0 {
            if is_cancelled(shared, entry) {
                return;
            }
            let max_read = if to_skip > 0 {
                (to_skip as usize).min(buf.len())
            } else {
                (remaining_in_chunk as usize).min(buf.len())
            };
            match reader.read(&mut buf[..max_read]) {
                Ok(0) => break,
                Ok(n) => {
                    if to_skip > 0 {
                        let skipped = (n as u64).min(to_skip);
                        to_skip -= skipped;
                        continue;
                    }
                    collected.extend_from_slice(&buf[..n]);
                    let n_u64 = n as u64;
                    chunk_written += n_u64;
                    remaining_in_chunk = remaining_in_chunk.saturating_sub(n_u64);
                    if remaining_in_chunk == 0 && !cached {
                        store_cached_chunk(shared, entry, cursor, std::mem::take(&mut collected));
                        cached = true;
                    }
                    if let Err(err) = stream.write_all(&buf[..n]) {
                        if !is_client_disconnect(&err) {
                            log::debug!("stream proxy client write error: {err}");
                        }
                        return;
                    }
                }
                Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(err) => {
                    log::debug!("stream proxy upstream read error: {err}");
                    return;
                }
            }
        }

        if chunk_written == 0 {
            break;
        }
        if !cached && !collected.is_empty() {
            store_cached_chunk(shared, entry, cursor, collected);
        }
        cursor = cursor.saturating_add(chunk_written);
        if status == 200 {
            break;
        }
    }

    let _ = stream.flush();
}

fn serve_unknown_length(
    stream: &mut TcpStream,
    shared: &ProxyShared,
    entry: &RegisteredStream,
    content_type: &str,
) {
    let mut req = shared
        .agent
        .get(&entry.upstream_url)
        .header("Accept", "*/*");
    if let Some(ref ua) = entry.user_agent {
        req = req.header("User-Agent", ua.as_str());
    }

    let Ok(mut resp) = req.call() else {
        write_simple_status(stream, 502, "Bad Gateway");
        return;
    };
    let status = resp.status().as_u16();
    if status >= 400 {
        write_simple_status(stream, status, "Upstream Error");
        return;
    }

    let mut header = format!("HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\n");
    if let Some(len) = resp.body().content_length() {
        header.push_str(&format!("Content-Length: {len}\r\n"));
    }
    header.push_str("Connection: close\r\n\r\n");
    if stream.write_all(header.as_bytes()).is_err() {
        return;
    }

    let mut reader = resp.body_mut().as_reader();
    let mut buf = [0u8; STREAM_IO_SLICE_BYTES];
    loop {
        if is_cancelled(shared, entry) {
            break;
        }
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if stream.write_all(&buf[..n]).is_err() {
                    break;
                }
            }
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    let _ = stream.flush();
}

fn is_client_disconnect(err: &std::io::Error) -> bool {
    matches!(
        err.kind(),
        ErrorKind::BrokenPipe
            | ErrorKind::ConnectionReset
            | ErrorKind::ConnectionAborted
            | ErrorKind::WriteZero
    )
}

fn write_simple_status(stream: &mut TcpStream, code: u16, reason: &str) {
    let msg = format!("HTTP/1.1 {code} {reason}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    let _ = stream.write_all(msg.as_bytes());
    let _ = stream.flush();
}

fn write_range_not_satisfiable(stream: &mut TcpStream, total: u64) {
    let msg = format!(
        "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{total}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    let _ = stream.write_all(msg.as_bytes());
    let _ = stream.flush();
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use super::*;

    #[test]
    fn parses_range_headers_content_range_and_clen_query_param() {
        assert_eq!(
            parse_range_header("bytes=0-1023"),
            ClientRange::Bounds(0, 1023)
        );
        assert_eq!(parse_range_header("bytes=4096-"), ClientRange::From(4096));
        assert_eq!(parse_range_header("bytes=-512"), ClientRange::Suffix(512));
        assert_eq!(parse_range_header("bytes=bad"), ClientRange::Invalid);
        assert_eq!(
            parse_content_range_total("bytes 0-0/1234567"),
            Some(1_234_567)
        );
        assert_eq!(parse_content_range_total("bytes 0-0/*"), None);
        assert_eq!(
            extract_clen_query_param(
                "https://rr1.example.invalid/videoplayback?itag=137&clen=98765432&mime=video%2Fmp4"
            ),
            Some(98_765_432)
        );
        assert_eq!(
            extract_clen_query_param("https://example.invalid/clip.mp4"),
            None
        );
    }

    #[test]
    fn session_chunk_cache_supports_arbitrary_offsets_and_lru_eviction() {
        let mut cache = SessionChunkCache::new(1024);
        cache.insert(1, 0, Arc::new(vec![1u8; 512]));
        cache.insert(1, 512, Arc::new(vec![2u8; 512]));

        // Touch offset 100 inside block 0 -> promotes block 0 to MRU.
        let (data, rel, avail) = cache.lookup(1, 100).expect("hit inside block 0");
        assert_eq!(rel, 100);
        assert_eq!(avail, 412);
        assert_eq!(data[rel], 1);

        // Insert block 2 (512 bytes) -> evicts LRU block 1 (start=512), keeps block 0 (start=0).
        cache.insert(1, 1024, Arc::new(vec![3u8; 512]));
        assert!(cache.lookup(1, 600).is_none());
        assert!(cache.lookup(1, 0).is_some());
        assert!(cache.lookup(1, 1100).is_some());
    }

    #[test]
    fn proxies_zero_buffer_burst_caches_ram_seeks_and_resets_session() {
        let payload: Vec<u8> = (0..20_480_u32).map(|i| (i % 251) as u8).collect();
        let origin_payload = Arc::new(payload.clone());
        let range_requests_seen = Arc::new(AtomicUsize::new(0));
        let seen_ua = Arc::new(Mutex::new(None::<String>));

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind origin");
        let origin_addr = listener.local_addr().expect("origin addr");
        let stop_origin = Arc::new(AtomicBool::new(false));

        let origin_stop = Arc::clone(&stop_origin);
        let origin_hits = Arc::clone(&range_requests_seen);
        let origin_ua = Arc::clone(&seen_ua);
        let origin_thread = thread::spawn(move || {
            for conn in listener.incoming() {
                if origin_stop.load(Ordering::Acquire) {
                    break;
                }
                let Ok(mut s) = conn else { continue };
                if origin_stop.load(Ordering::Acquire) {
                    break;
                }
                let Ok(cloned) = s.try_clone() else { continue };
                let mut reader = BufReader::new(cloned);
                let mut req_line = String::new();
                if reader.read_line(&mut req_line).unwrap_or(0) == 0 {
                    continue;
                }
                let mut range_hdr = None;
                let mut ua_hdr = None;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        break;
                    }
                    let t = line.trim();
                    if t.is_empty() {
                        break;
                    }
                    if let Some((k, v)) = t.split_once(':') {
                        if k.trim().eq_ignore_ascii_case("range") {
                            range_hdr = Some(v.trim().to_owned());
                        } else if k.trim().eq_ignore_ascii_case("user-agent") {
                            ua_hdr = Some(v.trim().to_owned());
                        }
                    }
                }
                if let Some(ua) = ua_hdr
                    && let Ok(mut g) = origin_ua.lock()
                {
                    *g = Some(ua);
                }
                let total = origin_payload.len() as u64;
                match range_hdr.as_deref().map(parse_range_header) {
                    Some(ClientRange::Bounds(start, end)) => {
                        origin_hits.fetch_add(1, Ordering::AcqRel);
                        let end = end.min(total - 1);
                        let slice = &origin_payload[start as usize..=end as usize];
                        let hdr = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Type: video/mp4\r\nContent-Range: bytes {start}-{end}/{total}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            slice.len()
                        );
                        let _ = s.write_all(hdr.as_bytes());
                        let _ = s.write_all(slice);
                    }
                    _ => {
                        let _ = s.write_all(
                            b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        );
                    }
                }
                let _ = s.flush();
            }
        });

        // 4 KiB chunks exercise zero-buffer initial burst + 2-chunk prefetch + RAM cache hits.
        let proxy = StreamProxy::start_with_chunk_size(None, 4096).expect("start stream proxy");
        let local_url = proxy.register_stream(
            format!("http://{origin_addr}/videoplayback?clen=20480"),
            Some("EcclesiaTestUA/1.0".to_owned()),
            Some("video/mp4; codecs=\"avc1.640028\"".to_owned()),
        );

        let client = ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                .http_status_as_error(false)
                .build(),
        );

        // HEAD uses clen= with 0 upstream requests.
        let head = client.head(&local_url).call().expect("HEAD proxy");
        assert_eq!(head.status().as_u16(), 200);
        assert_eq!(range_requests_seen.load(Ordering::Acquire), 0);
        assert_eq!(
            head.headers()
                .get("content-length")
                .and_then(|v| v.to_str().ok()),
            Some("20480")
        );

        // Initial read pins header (0..4096) and populates session cache before final socket write.
        let mut hdr_resp = client
            .get(&local_url)
            .header("Range", "bytes=0-4095")
            .call()
            .expect("header GET");
        assert_eq!(hdr_resp.status().as_u16(), 206);
        assert_eq!(
            hdr_resp.body_mut().read_to_vec().expect("header body"),
            &payload[..4096]
        );
        let hits_after_header = range_requests_seen.load(Ordering::Acquire);
        assert_eq!(hits_after_header, 1);

        // Re-reading pinned header hits 0ms RAM with 0 additional upstream requests.
        let mut hdr_again = client
            .get(&local_url)
            .header("Range", "bytes=128-2047")
            .call()
            .expect("cached header GET");
        assert_eq!(
            hdr_again.body_mut().read_to_vec().expect("cached body"),
            &payload[128..2048]
        );
        assert_eq!(
            range_requests_seen.load(Ordering::Acquire),
            hits_after_header
        );

        // Seek read streams first burst zero-buffer + prefetches remaining chunks.
        let mut seek_resp = client
            .get(&local_url)
            .header("Range", "bytes=5000-")
            .call()
            .expect("ranged GET");
        assert_eq!(seek_resp.status().as_u16(), 206);
        assert_eq!(
            seek_resp
                .headers()
                .get("content-range")
                .and_then(|v| v.to_str().ok()),
            Some("bytes 5000-20479/20480")
        );
        let received = seek_resp.body_mut().read_to_vec().expect("read body");
        assert_eq!(received, &payload[5000..]);
        let hits_after_seek = range_requests_seen.load(Ordering::Acquire);
        assert!(hits_after_seek >= 5);

        // Scrubbing back inside the previously streamed range hits 0ms RAM cache (0 new WAN hits!).
        let mut scrub_back = client
            .get(&local_url)
            .header("Range", "bytes=9200-15000")
            .call()
            .expect("cached scrub GET");
        assert_eq!(
            scrub_back.body_mut().read_to_vec().expect("scrub body"),
            &payload[9200..=15000]
        );
        assert_eq!(range_requests_seen.load(Ordering::Acquire), hits_after_seek);

        assert_eq!(
            seen_ua.lock().expect("ua lock").as_deref(),
            Some("EcclesiaTestUA/1.0")
        );

        proxy.reset_session();
        let gone = client.get(&local_url).call().expect("post-reset GET");
        assert_eq!(gone.status().as_u16(), 404);

        proxy.shutdown();
        stop_origin.store(true, Ordering::Release);
        let _ = TcpStream::connect_timeout(&origin_addr, Duration::from_millis(200));
        let _ = origin_thread.join();
    }

    #[test]
    fn scales_4k_high_bitrate_chunks_and_caps_audio_chunks() {
        let proxy = StreamProxy::start(None).expect("start default proxy");
        let video_4k_url = proxy.register_stream(
            "http://127.0.0.1:9/videoplayback?clen=134217728&mime=video%2Fwebm".to_owned(),
            None,
            Some("video/webm; codecs=\"vp09.00.51.08\"".to_owned()),
        );
        let audio_url = proxy.register_stream(
            "http://127.0.0.1:9/videoplayback?clen=8388608&mime=audio%2Fmp4".to_owned(),
            None,
            Some("audio/mp4; codecs=\"mp4a.40.2\"".to_owned()),
        );

        let v_token = video_4k_url.rsplit_once("/stream/").expect("video token").1;
        let a_token = audio_url.rsplit_once("/stream/").expect("audio token").1;
        let routes = proxy.shared.routes.lock().expect("routes lock");
        assert_eq!(
            routes.get(v_token).expect("video route").chunk_bytes,
            HIGH_BITRATE_VIDEO_CHUNK_BYTES
        );
        assert_eq!(
            routes.get(a_token).expect("audio route").chunk_bytes,
            DEFAULT_AUDIO_PROXY_CHUNK_BYTES
        );
        drop(routes);
        proxy.shutdown();
    }
}
